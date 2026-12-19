use std::collections::HashMap;

use detached_core::git::error_summary;
use detached_core::processes::gate::Status;
use detached_core::sessions::acceptance::{Action, Merge, Outcome, Row, Selection};
use detached_core::sessions::{ComparisonBase, Overlap, Workset};
use detached_core::types::{FileChange, Side};
use gpui_kit::base::{ElementExt, TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, ClipboardItem, Context, Div, Entity, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
    relative,
};
use kernel::calls::{Scope, ScopeId};
use kernel::doc::DiffDoc;
use kernel::resource::Interest;
use kernel::workset::acceptance::{self, Draft, Run};
use kernel::workspace::Workspace;

use super::{data, readiness};
use crate::files::{Compared, DiffOptions, DiffView, compared};
use crate::{keymap, sessions, util};
use ui::key_hints::HintClick;
use ui::theme::{mono, review, room};
use ui::{self, Signal, radius, space, text, theme};

pub(super) struct Review {
    selected: Option<String>,
    selected_scope: Option<ScopeId>,
    /// Skipped sessions go to the end of the queue, in the order skipped.
    skipped: Vec<String>,
    current: Option<Current>,
    selections: HashMap<(ScopeId, String), DiffSelection>,
    narrow: bool,
    show_table: bool,
    confirm: Option<(Action, Vec<Selection>)>,
    overlaps: HashMap<String, Interest<Vec<Overlap>>>,
    _workspace: Subscription,
}

const COL_WEIGHTS: [f32; 6] = [1.2, 1.4, 1.0, 1.2, 0.8, 1.8];

#[derive(Clone)]
struct DiffSelection {
    repo: String,
    path: String,
    split: Option<bool>,
}

struct Current {
    scope: Scope,
    id: String,
    rows: Interest<Vec<Row>>,
    run: Entity<Run>,
    files: Vec<(String, String, Interest<Compared>)>,
    diff: Option<(DiffDoc, Entity<DiffView>)>,
    restore: Option<DiffSelection>,
    _run: Subscription,
}

impl Current {
    fn merge_rows<'a>(&self, cx: &'a App) -> Option<&'a [Row]> {
        let w = Workspace::get(cx);
        if w.scope().id() != self.scope.id() {
            return None;
        }
        let set = w.sessions().iter().find(|set| set.id == self.id)?;
        // A merge waits for a fresh preview; Overview's cards may show the last one.
        acceptance::loaded_preview(cx, set).filter(|_| !self.rows.read(cx).loading())
    }

    fn online(&self, cx: &App) -> bool {
        let scope = Workspace::get(cx).scope();
        scope.id() == self.scope.id() && scope.is_connected()
    }

    fn can_confirm(&self, action: &Action, selected: &[Selection], cx: &App) -> bool {
        if *action != Action::Merge {
            return true;
        }
        self.merge_rows(cx).is_some_and(|rows| {
            selected.iter().all(|expected| {
                rows.iter().any(|row| {
                    row.checkout == expected.checkout
                        && readiness::can_merge(row)
                        && row.selection().as_ref() == Some(expected)
                })
            })
        })
    }
}

impl Review {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            selected: None,
            selected_scope: None,
            skipped: vec![],
            current: None,
            selections: HashMap::new(),
            narrow: false,
            show_table: false,
            confirm: None,
            overlaps: HashMap::new(),
            _workspace: cx.observe(&Workspace::global(cx), |_, _, cx| cx.notify()),
        }
    }

    pub fn select(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().id().clone();
        if let Some(id) = id
            && (self.selected.as_ref() != Some(&id) || self.selected_scope.as_ref() != Some(&scope))
        {
            self.release(cx);
            self.selected = Some(id);
            self.selected_scope = Some(scope);
        }
        cx.notify();
    }

    pub fn release(&mut self, cx: &mut Context<Self>) {
        if let Some(current) = self.current.take() {
            let selection = current.restore.or_else(|| {
                let (doc, view) = current.diff?;
                Some(DiffSelection {
                    repo: doc.repo,
                    path: doc.path,
                    split: view.read(cx).review_split(),
                })
            });
            if let Some(selection) = selection {
                self.selections
                    .insert((current.scope.id().clone(), current.id), selection);
            }
        }
        self.confirm = None;
    }

    pub fn retained_selection(&self, cx: &App) -> bool {
        self.selected_scope.as_ref() == Some(Workspace::get(cx).scope().id())
            && self
                .selected
                .as_ref()
                .is_some_and(|id| self.queue(cx).iter().any(|set| set.id == *id))
    }

    pub fn active(&self) -> bool {
        self.current.is_some()
    }

    fn queue(&self, cx: &App) -> Vec<Workset> {
        let mut sets: Vec<_> = Workspace::get(cx)
            .sessions()
            .iter()
            .filter(|s| s.listed() && !s.members.is_empty())
            .cloned()
            .collect();
        sets.sort_by_key(|s| {
            self.skipped
                .iter()
                .position(|id| *id == s.id)
                .map(|i| i + 1)
        });
        sets
    }

    pub fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let sets = self.queue(cx);
        if let Some(i) = sets
            .iter()
            .position(|s| Some(&s.id) == self.selected.as_ref())
        {
            let next = (i as isize + delta).rem_euclid(sets.len() as isize) as usize;
            self.select(Some(sets[next].id.clone()), cx);
        }
    }

    pub fn skip(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let sets = self.queue(cx);
        if sets.len() < 2 {
            return;
        }
        let at = sets.iter().position(|s| s.id == id);
        self.skipped.retain(|s| *s != id);
        self.skipped.push(id.clone());
        let sets = self.queue(cx);
        let next = at
            .and_then(|i| sets.get(i))
            .filter(|s| s.id != id)
            .or(sets.first());
        if let Some(next) = next {
            self.select(Some(next.id.clone()), cx);
        }
    }

    pub fn rework(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.current.as_ref().map(|c| c.id.clone()) {
            window.defer(cx, move |w, cx| sessions::open_review(&id, w, cx));
        }
    }

    pub fn merge(&mut self, cx: &mut Context<Self>) {
        self.request(Action::Merge, cx);
    }

    fn request(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(current) = &self.current else { return };
        if !current.online(cx) || self.confirm.is_some() || current.run.read(cx).running {
            return;
        }
        let rows = match action {
            Action::Merge => current.merge_rows(cx),
            _ => current.rows.loaded(cx).and_then(|r| r.value.as_deref()),
        };
        let Some(rows) = rows else {
            return;
        };
        let rows: Vec<_> = rows
            .iter()
            .filter(|r| match action {
                Action::Merge => readiness::can_merge(r),
                Action::Rebase => r.can_rebase(),
                Action::Publish { .. } => r.can_publish(),
                Action::Check => false,
            })
            .filter_map(Row::selection)
            .collect();
        if rows.is_empty() {
            return;
        }
        if rows.len() == 1 && action == Action::Merge {
            Self::start(current, rows, action, cx);
        } else {
            self.confirm = Some((action, rows));
            cx.notify();
        }
    }

    pub fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some(current) = &self.current else { return };
        if !current.online(cx) || current.run.read(cx).running {
            return;
        }
        if let Some((action, rows)) = self
            .confirm
            .take_if(|(action, rows)| current.can_confirm(action, rows, cx))
        {
            Self::start(current, rows, action, cx);
            cx.notify();
        }
    }

    fn start(current: &Current, rows: Vec<Selection>, action: Action, cx: &mut App) {
        let scope = Workspace::get(cx).scope();
        if scope.id() != current.scope.id() || !scope.is_connected() {
            return;
        }
        let done = scope.accept_session(cx, current.id.clone(), rows, action);
        kernel::spawn(cx, async move |cx| {
            if let Err(error) = done.await {
                cx.update(|cx| {
                    kernel::activity::Activity::global(cx)
                        .update(cx, |a, cx| a.say(error.to_string(), true, cx));
                });
            }
        })
        .detach();
    }

    /// Keeps a compare per member with a base, and the inline diff on a file they list.
    fn sync_files(&mut self, cx: &mut Context<Self>) {
        let Some(current) = &mut self.current else {
            return;
        };
        let bases: Vec<_> = current
            .rows
            .loaded(cx)
            .and_then(|r| r.value.as_deref())
            .into_iter()
            .flatten()
            .filter_map(|row| match &row.base {
                ComparisonBase::Selected { sha: Ok(sha), .. } => {
                    Some((row.checkout.clone(), sha.clone()))
                }
                _ => None,
            })
            .collect();
        if !current
            .files
            .iter()
            .map(|(repo, sha, _)| (repo, sha))
            .eq(bases.iter().map(|(repo, sha)| (repo, sha)))
        {
            current.files = bases
                .into_iter()
                .map(|(checkout, sha)| {
                    let compare = Interest::view(compared(cx, &checkout, &sha), cx);
                    (checkout, sha, compare)
                })
                .collect();
        }
        let docs = files(current, cx);
        let waiting = current.rows.loaded(cx).is_none()
            || current
                .files
                .iter()
                .any(|(_, _, interest)| interest.loaded(cx).is_none());
        if let Some(restore) = &current.restore {
            if let Some((doc, _)) = docs
                .iter()
                .find(|(doc, _)| doc.repo == restore.repo && doc.path == restore.path)
            {
                let restore = current.restore.take().unwrap();
                show(current, doc.clone(), restore.split, cx);
                return;
            }
            if waiting {
                return;
            }
            current.restore = None;
        }
        let shown = current.diff.as_ref().map(|(doc, _)| doc);
        match docs.first() {
            _ if waiting && shown.is_some() => {}
            None => current.diff = None,
            Some(_) if shown.is_some_and(|s| docs.iter().any(|(d, _)| d == s)) => {}
            Some((doc, _)) => {
                let preferred = shown
                    .and_then(|shown| {
                        docs.iter()
                            .find(|(d, _)| d.repo == shown.repo && d.path == shown.path)
                    })
                    .map_or(doc, |(d, _)| d);
                show(current, preferred.clone(), None, cx);
            }
        }
    }

    fn details(
        &self,
        set: &Workset,
        queue_len: usize,
        narrow: bool,
        cx: &Context<Self>,
    ) -> (Div, Option<AnyElement>) {
        let Some(current) = &self.current else {
            return (div(), None);
        };
        let t = theme(cx);
        let run = current.run.read(cx);
        let running = run.running;
        let online = current.online(cx);
        let meta = data::session_signal(cx, Some(set));
        let overlap = self
            .overlaps
            .get(&set.id)
            .and_then(|o| o.loaded(cx))
            .and_then(|o| o.value.as_deref())
            .map(|o| match o {
                [] => "No file overlap with other sessions".to_owned(),
                o => o
                    .iter()
                    .map(|o| format!("Overlaps {} on {}", o.session, o.paths.join(", ")))
                    .collect::<Vec<_>>()
                    .join(" · "),
            });
        let sid = set.id.clone();
        let status = status_text(&meta);
        let head = div()
            .flex()
            .flex_col()
            .gap(space::XS)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::MD)
                    .child(ui::signal_dot(meta.signal, cx))
                    .child(
                        div()
                            .id("review.title")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(text::body())
                            .child(set.name.clone()),
                    )
                    .when(queue_len <= 1, |d| {
                        d.child(
                            ui::signal_pill(
                                ("review.status", 0usize),
                                meta.sub_right_signal.unwrap_or(Signal::Neutral),
                                status.clone(),
                                cx,
                            )
                            .test_support()
                            .aria_label(status),
                        )
                    })
                    .child(
                        ui::quiet_button("review.room", "Open room →", cx)
                            .test_support()
                            .on_hint_click(move |_, w, cx| sessions::select(&sid, w, cx)),
                    ),
            )
            .child(
                div()
                    .font_family(mono(cx))
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(
                        std::iter::once(meta.sub_left)
                            .chain(overlap)
                            .collect::<Vec<_>>()
                            .join(" · "),
                    ),
            );

        let resource = current.rows.read(cx);
        let loaded = current.rows.loaded(cx);
        let refresh = |id, label: &'static str, enabled: bool| {
            let b = ui::quiet_button(id, label, cx)
                .role(Role::Button)
                .aria_label(label)
                .when(!enabled, |b| b.opacity(0.5).cursor_default())
                .when(enabled, |b| {
                    b.tab_index(0).on_hint_click(cx.listener(|this, _, _, cx| {
                        if let Some(current) = &this.current
                            && !current.rows.read(cx).loading()
                        {
                            current.rows.refresh(cx);
                        }
                    }))
                });
            ui::disabled(b, !enabled).test_support()
        };
        let Some(rows) = resource.value.as_deref() else {
            return (
                div().flex().flex_col().gap(space::LG).child(head).child(
                    match loaded.and_then(|r| r.error.as_ref()) {
                        Some(error) => div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .child(ui::placeholder(error.to_string(), cx))
                            .child(refresh("review.retry", "Retry", !resource.loading())),
                        None => div().child(ui::placeholder("Loading repository acceptance…", cx)),
                    },
                ),
                None,
            );
        };
        let merge_rows = current.merge_rows(cx);
        let merge_targets: Vec<_> = merge_rows
            .into_iter()
            .flatten()
            .filter(|r| readiness::can_merge(r))
            .collect();
        let merge = merge_targets.len();
        let merge_label = format!("Accept & merge ({})", repos(merge));
        let merge_aria = match merge_targets.as_slice() {
            [row] if rows.len() > 1 => format!(
                "Accept & merge {} · {} excluded",
                Workspace::get(cx).name_of(&row.repo),
                rows.len() - 1,
            ),
            _ => merge_label.clone(),
        };
        let availability = if !online {
            "Reconnect to check merge availability".into()
        } else if running {
            "Acceptance in progress".into()
        } else if let Some(error) = loaded.and_then(|r| r.error.as_ref()) {
            format!("Merge availability unknown · {error}")
        } else if let Some(rows) = merge_rows {
            readiness::summary(rows)
        } else if current.rows.read(cx).loading() {
            "Checking merge availability…".into()
        } else {
            "Merge availability unknown · Refresh to check again".into()
        };
        // The table can show cached rows while the selected session's load is pending.
        let action_rows = loaded.and_then(|r| r.value.as_deref()).unwrap_or_default();
        let rebase = action_rows.iter().filter(|r| r.can_rebase()).count();
        let publish = action_rows.iter().filter(|r| r.can_publish()).count();
        let actions = match &self.confirm {
            Some((action, rows)) => confirmation(
                action,
                rows,
                online,
                current.can_confirm(action, rows, cx),
                cx,
            )
            .into_any_element(),
            None => {
                let left = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(space::SM)
                    .when(queue_len > 1, |d| {
                        d.child(hinted(
                            "review.skip",
                            "Move to end of queue",
                            cx.listener(|this, _, _, cx| this.skip(cx)),
                            cx,
                        ))
                    })
                    .child(hinted(
                        "review.rework",
                        "Rework via Diff Notes",
                        cx.listener(|this, _, w, cx| this.rework(w, cx)),
                        cx,
                    ))
                    .child(refresh("review.refresh", "Refresh", !resource.loading()));
                let right = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(space::SM)
                    .when(running, |d| {
                        d.child(div().text_color(t.muted).child("Working…"))
                    })
                    .when(online && !running && publish > 0, |d| {
                        let title = set.name.clone();
                        d.child(
                            ui::button(
                                "review.publish",
                                format!("Push & MR set ({})…", repos(publish)),
                                cx,
                            )
                            .test_support()
                            .on_hint_click(cx.listener(
                                move |this, _, _, cx| {
                                    let title = title.clone();
                                    this.request(Action::Publish { title }, cx);
                                },
                            )),
                        )
                    })
                    .when(online && !running && rebase > 0, |d| {
                        d.child(
                            ui::button(
                                "review.rebase",
                                format!("Rebase & accept ({})…", repos(rebase)),
                                cx,
                            )
                            .test_support()
                            .on_hint_click(
                                cx.listener(|this, _, _, cx| this.request(Action::Rebase, cx)),
                            ),
                        )
                    })
                    .when(online && !running && merge > 0, |d| {
                        let chord = keymap::chord_for("review.merge", cx);
                        let tip = (merge_aria != merge_label).then(|| merge_aria.clone());
                        d.child(
                            ui::primary_button("review.merge", merge_label.clone(), cx)
                                .test_support()
                                .role(Role::Button)
                                .aria_label(merge_aria)
                                .gap(space::SM)
                                .when_some(tip, |b, tip| {
                                    b.tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                                })
                                .when(!chord.is_empty(), |b| {
                                    b.child(
                                        ui::kbd(chord.clone(), cx)
                                            .id("review.merge.hint")
                                            .test_support()
                                            .aria_label(chord),
                                    )
                                })
                                .on_hint_click(cx.listener(|this, _, _, cx| this.merge(cx))),
                        )
                    });
                div()
                    .id("review.actions")
                    .test_support()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(space::SM)
                    .min_h(ui::theme::control::height())
                    .min_w_0()
                    .child(left)
                    .child(right)
                    .into_any_element()
            }
        };

        let header = [
            "Repository",
            "Base",
            "Commit / Ahead",
            "Gate",
            "Council",
            "Merge result",
        ];
        let table =
            div()
                .id("review.table")
                .test_support()
                .flex()
                .flex_col()
                .px(space::LG)
                .rounded(radius::ITEM)
                .bg(t.card)
                .child(
                    div()
                        .flex()
                        .gap(space::LG)
                        .py(space::MD)
                        .text_size(text::label())
                        .text_color(t.muted)
                        .children(header.into_iter().zip(COL_WEIGHTS).map(|(h, w)| {
                            div().flex_1().flex_grow(w).min_w_0().truncate().child(h)
                        })),
                )
                .children(rows.iter().enumerate().map(|(i, row)| {
                    Self::row(
                        current,
                        row,
                        i,
                        online && !running && self.confirm.is_none(),
                        merge_rows.is_some(),
                        cx,
                    )
                }));

        let avail_tip = availability.clone();
        let show_refreshing = resource.loading() && availability != "Checking merge availability…";
        let diff = Self::diff(current, narrow, cx);
        let body = div()
            .flex()
            .flex_col()
            .gap(space::LG)
            .pb(space::MD)
            .child(head)
            .when(narrow, |d| {
                d.child(
                    ui::quiet_button(
                        "review.toggleDetails",
                        if self.show_table {
                            "Hide repository details"
                        } else {
                            "Show repository details"
                        },
                        cx,
                    )
                    .test_support()
                    .tab_index(0)
                    .on_hint_click(cx.listener(|this, _, _, cx| {
                        this.show_table = !this.show_table;
                        cx.notify();
                    })),
                )
            })
            .when(!narrow || self.show_table, |d| d.child(table))
            .child(
                div()
                    .id("review.availability")
                    .test_support()
                    .aria_label(availability.clone())
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .min_w_0()
                    .overflow_hidden()
                    .text_size(text::small())
                    .tooltip(move |w, cx| Tooltip::new(avail_tip.clone()).build(w, cx))
                    .child(div().min_w_0().truncate().child(availability))
                    .when(show_refreshing, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .whitespace_nowrap()
                                .text_color(t.muted)
                                .child("· Refreshing…"),
                        )
                    }),
            )
            .children(diff);
        (body, Some(actions))
    }

    fn row(
        current: &Current,
        row: &Row,
        i: usize,
        allow_check: bool,
        merge_known: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let run = current.run.read(cx);
        let no_base = matches!(row.base, ComparisonBase::Unavailable(_));
        let base = match &row.base {
            ComparisonBase::Selected {
                reference,
                sha: Ok(sha),
            } => (reference.clone(), None, Some(short(sha))),
            ComparisonBase::Selected { sha: Err(e), .. } | ComparisonBase::Unavailable(e) => {
                (e.clone(), Some(Signal::Wait), None)
            }
        };
        let commit = match &row.commit {
            Ok(c) => match c.ahead {
                Ok(ahead) => format!("{} ↑{ahead}", short(&c.sha)),
                Err(_) => short(&c.sha).to_owned(),
            },
            Err(e) => e.clone(),
        };
        let (gate, gate_signal) = match &row.gate {
            Ok(Status::Unconfigured) => ("No check configured", Signal::Neutral),
            Ok(Status::Needed) => ("Check required", Signal::Wait),
            Ok(Status::Passed) => ("Passed", Signal::Ready),
            Ok(Status::Failed(_)) => ("Failed", Signal::Fail),
            Err(_) if readiness::needs_sharing(row) => {
                ("check.toml needs acceptance", Signal::Fail)
            }
            Err(e) if row.commit.is_ok() && !no_base => (e.as_str(), Signal::Fail),
            Err(_) => ("Unavailable", Signal::Neutral),
        };
        let council = data::council_status(cx, &row.checkout);
        let result = match &row.merge {
            Ok(Merge::NoCommits) => ("No commits ahead".into(), Signal::Neutral),
            Ok(Merge::AlreadyMerged) => ("Already merged".into(), Signal::Neutral),
            Ok(Merge::FastForward { .. }) if !merge_known => {
                ("Merge availability unknown".into(), Signal::Neutral)
            }
            Ok(Merge::FastForward { .. }) if !readiness::can_merge(row) => {
                ("Merge blocked by check".into(), Signal::Wait)
            }
            Ok(Merge::FastForward { .. }) => (
                format!(
                    "Fast-forward to {}",
                    row.target.as_deref().unwrap_or_default()
                ),
                Signal::Ready,
            ),
            Ok(Merge::Rebase { head, .. }) => (
                format!(
                    "Rebase onto {} · {}",
                    row.target.as_deref().unwrap_or_default(),
                    short(head)
                ),
                Signal::Wait,
            ),
            Err(_) if no_base => ("Needs a base".into(), Signal::Neutral),
            Err(e) if row.commit.is_ok() => (e.clone(), Signal::Fail),
            Err(_) => ("Unavailable".into(), Signal::Neutral),
        };
        let steps = readiness::next_steps(row)
            .into_iter()
            .filter(|step| *step != result.0 && step != gate && *step != commit)
            .collect::<Vec<_>>()
            .join(" · ");
        let note = match &row.gate {
            Ok(Status::Failed(e)) if !e.is_empty() => Some(e.clone()),
            _ => None,
        };
        let results = run.results.iter().filter(|(saved, _, outcome)| {
            saved.checkout == row.checkout
                && (matches!(outcome, Outcome::Failed(_))
                    || row.commit.as_ref().is_ok_and(|c| {
                        c.sha == saved.commit.sha
                            || matches!(outcome, Outcome::Rebased { sha } if *sha == c.sha)
                    }))
        });
        let results: Vec<_> = results
            .filter_map(|(_, _, outcome)| {
                let (message, signal) = match outcome {
                    Outcome::Merged => return None,
                    Outcome::Rebased { .. } if matches!(row.gate, Ok(Status::Needed)) => (
                        "Run the check on the rebased commit before accepting.".into(),
                        Signal::Wait,
                    ),
                    Outcome::Rebased { .. } => return None,
                    Outcome::Checked { passed, summary } => {
                        if !matches!(row.gate, Ok(Status::Needed)) {
                            return None;
                        }
                        if *passed {
                            (
                                "Check passed, but the checkout or definition changed.".into(),
                                Signal::Wait,
                            )
                        } else {
                            (format!("Check failed · {summary}"), Signal::Fail)
                        }
                    }
                    Outcome::Published(Ok(mr)) => {
                        let url = mr.web_url.clone();
                        let symbol = match mr.provider {
                            detached_core::types::Provider::Github
                            | detached_core::types::Provider::GithubEnterprise => "#",
                            _ => "!",
                        };
                        return Some(
                            div().child(
                                ui::quiet_button(
                                    ("review.mr", i),
                                    format!("Open {symbol}{}", mr.number),
                                    cx,
                                )
                                .test_support()
                                .on_hint_click(move |_, _, cx| cx.open_url(&url)),
                            ),
                        );
                    }
                    Outcome::Published(Err(e)) => (
                        format!("Pushed · MR failed · {}", error_summary(e)),
                        Signal::Fail,
                    ),
                    Outcome::Failed(e) => (error_summary(e), Signal::Fail),
                };
                Some(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::SM)
                        .text_size(text::small())
                        .child(ui::signal_dot(signal, cx))
                        .child(message),
                )
            })
            .collect();
        let check = (allow_check && row.can_check())
            .then(|| row.selection())
            .flatten()
            .map(|selection| {
                ui::quiet_button(("review.check", i), "Run check", cx)
                    .test_support()
                    .on_hint_click(cx.listener(move |this, _, _, cx| {
                        if let Some(current) = &this.current {
                            Self::start(current, vec![selection.clone()], Action::Check, cx);
                        }
                    }))
            });
        let extra = draft_controls(current, row, i, cx);
        let more = !steps.is_empty()
            || note.is_some()
            || check.is_some()
            || extra.is_some()
            || !results.is_empty();
        div()
            .id(("review.repo", i))
            .test_support()
            .flex()
            .flex_col()
            .gap(space::SM)
            .py(space::MD)
            .border_t_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::LG)
                    .child({
                        let repo_name = Workspace::get(cx).name_of(&row.repo).to_owned();
                        let tip = repo_name.clone();
                        div()
                            .id(("review.repoName", i))
                            .flex_1()
                            .flex_grow(COL_WEIGHTS[0])
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                            .child(repo_name)
                    })
                    .child(match base {
                        (reference, _, Some(sha)) => {
                            let tip = format!("{reference} @ {sha}");
                            div()
                                .id(("review.base", i))
                                .test_support()
                                .aria_label(tip.clone())
                                .flex()
                                .flex_1()
                                .flex_grow(COL_WEIGHTS[1])
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .gap(space::XS)
                                .font_family(mono(cx))
                                .text_size(text::small())
                                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                                .child(div().min_w_0().truncate().child(reference))
                                .child(div().flex_none().child(format!("@ {sha}")))
                                .into_any_element()
                        }
                        (error, signal, None) => {
                            cell(("review.base", i), error, signal, false, COL_WEIGHTS[1], cx)
                                .into_any_element()
                        }
                    })
                    .child(cell(
                        ("review.commit", i),
                        commit,
                        None,
                        true,
                        COL_WEIGHTS[2],
                        cx,
                    ))
                    .child(cell(
                        ("review.gate", i),
                        gate.into(),
                        Some(gate_signal),
                        false,
                        COL_WEIGHTS[3],
                        cx,
                    ))
                    .child(cell(
                        ("review.council", i),
                        council.0,
                        Some(council.1),
                        false,
                        COL_WEIGHTS[4],
                        cx,
                    ))
                    .child(cell(
                        ("review.result", i),
                        result.0,
                        Some(result.1),
                        false,
                        COL_WEIGHTS[5],
                        cx,
                    )),
            )
            .when(more, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::SM)
                        .when(!steps.is_empty(), |d| {
                            d.child(
                                div()
                                    .id(("review.nextSteps", i))
                                    .test_support()
                                    .aria_label(steps.clone())
                                    .text_size(text::small())
                                    .child(steps),
                            )
                        })
                        .when_some(note, |d, note| {
                            d.child(div().text_size(text::small()).child(note))
                        })
                        .children(extra)
                        .when_some(check, |d, check| d.child(div().child(check)))
                        .when(allow_check && readiness::needs_sharing(row), |d| {
                            let checkout = row.checkout.clone();
                            d.child(
                                div().child(
                                    ui::quiet_button(
                                        ("review.sharing", i),
                                        "Open check.toml in Sharing",
                                        cx,
                                    )
                                    .test_support()
                                    .tab_index(0)
                                    .on_hint_click(
                                        move |_, _, cx| {
                                            crate::settings::open_sharing_check(
                                                checkout.clone(),
                                                cx,
                                            );
                                        },
                                    ),
                                ),
                            )
                        })
                        .children(results),
                )
            })
    }

    fn diff(current: &Current, narrow: bool, cx: &Context<Self>) -> Option<Div> {
        let docs = files(current, cx);
        let (shown, view) = current.diff.clone()?;
        let t = theme(cx);
        let names = Workspace::get(cx);
        let rows = docs.into_iter().enumerate().map(|(i, (doc, change))| {
            let selected = doc == shown;
            let repo = current
                .rows
                .loaded(cx)
                .and_then(|r| r.value.as_deref())
                .and_then(|rows| rows.iter().find(|r| r.checkout == doc.repo))
                .map_or(doc.repo.as_str(), |r| names.name_of(&r.repo));
            let label = format!("{repo} / {}", doc.path);
            let item = ui::row(("review.file", i), selected, cx)
                .test_support()
                .aria_label(SharedString::from(label.clone()))
                .aria_selected(selected)
                .h(room::row())
                .child(ui::status(util::status_of(&change), cx))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(mono(cx))
                        .text_size(text::small())
                        .child(label),
                )
                .on_hint_click(cx.listener(move |this, _, _, cx| {
                    if let Some(current) = &mut this.current {
                        current.restore = None;
                        show(current, doc.clone(), None, cx);
                    }
                }));
            item.into_any_element()
        });
        let rows: Vec<AnyElement> = rows.collect();
        Some(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(space::XS)
                .child(
                    div()
                        .id("review.files")
                        .flex()
                        .flex_col()
                        .when(narrow, |d| d.max_h(gpui_kit::px(88.)).overflow_y_scroll())
                        .children(rows),
                )
                .child(
                    div()
                        .id("review.diff")
                        .test_support()
                        .flex_1()
                        .min_h(room::DIFF_MIN)
                        .rounded(radius::ITEM)
                        .overflow_hidden()
                        .bg(t.code)
                        .child(view),
                ),
        )
    }
}

fn files(current: &Current, cx: &App) -> Vec<(DiffDoc, FileChange)> {
    current
        .files
        .iter()
        .filter_map(|(checkout, _, i)| Some((checkout, i.loaded(cx)?.value.as_ref()?)))
        .flat_map(|(checkout, (info, changes))| {
            changes.iter().map(|c| {
                let doc = DiffDoc {
                    repo: checkout.clone(),
                    path: c.path.clone(),
                    orig_path: c.orig_path.clone(),
                    left: Side::Rev {
                        rev: info.merge_base.clone(),
                    },
                    right: Side::Worktree,
                };
                (doc, c.clone())
            })
        })
        .collect()
}

fn show(current: &mut Current, doc: DiffDoc, split: Option<bool>, cx: &mut Context<Review>) {
    let view = match current.diff.take() {
        Some((_, view)) => {
            view.update(cx, |v, cx| v.show(doc.clone(), cx));
            view
        }
        None => {
            let (scope, doc) = (current.scope.clone(), doc.clone());
            cx.new(|cx| {
                let mut view = DiffView::in_scope(scope, doc, DiffOptions::default(), cx);
                view.set_review_split(split, cx);
                view
            })
        }
    };
    view.read(cx).raise(cx);
    current.diff = Some((doc, view));
    cx.notify();
}

fn confirmation(
    action: &Action,
    rows: &[Selection],
    online: bool,
    enabled: bool,
    cx: &Context<Review>,
) -> impl IntoElement + use<> {
    let verb = match action {
        Action::Rebase => "Rebase and accept",
        Action::Merge => "Merge",
        Action::Publish { .. } => "Push and open MRs for",
        Action::Check => "Check",
    };
    let names = rows
        .iter()
        .map(|r| {
            let name = Workspace::get(cx).name_of(&r.repo);
            let target = r.target.as_deref().unwrap_or_default();
            format!("{name} ({} → {target})", r.commit.branch)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let chord = keymap::chord_for("review.confirm", cx);
    let summary = format!("{verb} {names}?");
    let available = online && enabled;
    let note = if !online {
        Some("Connection lost. Reconnect to confirm these repositories.")
    } else if !enabled && *action == Action::Merge {
        Some("Cancel to review the current merge availability.")
    } else if *action == Action::Rebase {
        Some("A configured check must pass again on the rebased commit.")
    } else {
        None
    };
    let tip = match note {
        Some(n) => format!("{summary} {n}"),
        None => summary.clone(),
    };
    div()
        .id("review.confirmation")
        .test_support()
        .role(Role::Group)
        .aria_label(summary.clone())
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(space::SM)
        .min_h(ui::theme::control::height())
        .min_w_0()
        .child(
            div()
                .id("review.confirmation.text")
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(space::SM)
                .overflow_hidden()
                .text_size(text::small())
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .child(div().min_w_0().truncate().child(summary))
                .when(!online, |d| {
                    let message = "Connection lost. Reconnect to confirm these repositories.";
                    d.child(
                        div()
                            .id("review.confirm.offline")
                            .test_support()
                            .role(Role::Status)
                            .aria_label(message)
                            .min_w_0()
                            .truncate()
                            .text_color(theme(cx).warning)
                            .child(message),
                    )
                })
                .when(online && !enabled && *action == Action::Merge, |d| {
                    d.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme(cx).muted)
                            .child("Cancel to review the current merge availability."),
                    )
                })
                .when(online && *action == Action::Rebase, |d| {
                    d.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(theme(cx).muted)
                            .child("A configured check must pass again on the rebased commit."),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .flex_none()
                .items_center()
                .gap(space::SM)
                .child(
                    ui::quiet_button("review.cancel", "Cancel", cx)
                        .test_support()
                        .on_hint_click(cx.listener(|this, _, _, cx| {
                            this.confirm = None;
                            cx.notify();
                        })),
                )
                .when(!online || enabled, |d| {
                    let button = ui::primary_button("review.confirm", "Confirm", cx)
                        .role(Role::Button)
                        .aria_label("Confirm")
                        .gap(space::SM)
                        .when(!available, |b| b.opacity(0.5).cursor_default())
                        .when(available, |b| {
                            b.when(!chord.is_empty(), |b| b.child(ui::kbd(chord, cx)))
                                .on_hint_click(cx.listener(|this, _, _, cx| this.confirm(cx)))
                        });
                    d.child(ui::disabled(button, !available).test_support())
                }),
        )
}

fn hinted(
    id: &'static str,
    label: &'static str,
    click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let chord = keymap::chord_for(id, cx);
    ui::quiet_button(id, label, cx)
        .test_support()
        .gap(space::SM)
        .when(!chord.is_empty(), |b| b.child(ui::kbd(chord, cx)))
        .on_hint_click(click)
}

fn repos(n: usize) -> String {
    if n == 1 {
        "1 repo".into()
    } else {
        format!("{n} repos")
    }
}

fn draft_controls(current: &Current, row: &Row, i: usize, cx: &App) -> Option<Div> {
    let run = current.run.read(cx);
    let scope = Workspace::get(cx).scope();
    let online = scope.id() == current.scope.id() && scope.is_connected();
    let mut controls = div().flex().flex_col().gap(space::SM);
    let mut actions = div().flex().gap(space::SM);
    let staged = row.staged.as_ref().ok().and_then(Option::as_ref);
    if let Some(draft) = run.drafts.get(&row.checkout) {
        match draft {
            Draft::Running(op) => {
                let (id, checkout, op) = (current.id.clone(), row.checkout.clone(), *op);
                let scope = scope.clone();
                return Some(
                    controls.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::small())
                            .child("Drafting commit message…")
                            .when(online, |row| {
                                row.child(
                                    ui::quiet_button(
                                        ("review.draft.cancel", i),
                                        "Cancel draft",
                                        cx,
                                    )
                                    .test_support()
                                    .on_hint_click(
                                        move |_, _, cx| {
                                            let done = scope.cancel_commit_draft(
                                                cx,
                                                id.clone(),
                                                checkout.clone(),
                                                op,
                                            );
                                            report_draft(done, cx);
                                        },
                                    ),
                                )
                            }),
                    ),
                );
            }
            Draft::Ready(message) => {
                let stale = message.stale || staged != Some(&message.staged);
                controls = controls.child(field(
                    "Commit message draft",
                    ("review.draft.text", i),
                    message.text.clone(),
                    None,
                    cx,
                ));
                if stale {
                    let label = "Stale · HEAD or staged changes moved";
                    controls = controls.child(
                        div()
                            .id(("review.draft.stale", i))
                            .test_support()
                            .aria_label(label)
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::small())
                            .child(ui::signal_dot(Signal::Wait, cx))
                            .child(label),
                    );
                } else if online {
                    let text = message.text.clone();
                    actions = actions.child(
                        ui::quiet_button(("review.draft.copy", i), "Copy message", cx)
                            .test_support()
                            .on_hint_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                            }),
                    );
                }
            }
        }
    } else if staged.is_none() {
        return row.staged.as_ref().err().map(|error| {
            field(
                "Commit message draft",
                ("review.draft.error", i),
                error.clone(),
                Some(Signal::Fail),
                cx,
            )
        });
    }
    if online && let (Some(staged), Some(selection)) = (staged.cloned(), row.selection()) {
        let id = current.id.clone();
        let scope = scope.clone();
        actions = actions.child(
            ui::quiet_button(("review.draft", i), "Draft commit message with AI", cx)
                .test_support()
                .on_hint_click(move |_, _, cx| {
                    let done = scope.draft_commit_message(
                        cx,
                        id.clone(),
                        selection.clone(),
                        staged.clone(),
                    );
                    report_draft(done, cx);
                }),
        );
    }
    Some(controls.child(actions))
}

fn report_draft(done: gpui_kit::Task<detached_core::error::Result<()>>, cx: &App) {
    kernel::spawn(cx, async move |cx| {
        if let Err(error) = done.await {
            cx.update(|cx| crate::chat::say(format!("Draft commit message: {error}"), cx));
        }
    })
    .detach();
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn cell(
    id: (&'static str, usize),
    value: String,
    signal: Option<Signal>,
    code: bool,
    weight: f32,
    cx: &App,
) -> impl IntoElement {
    let tip = value.clone();
    div()
        .id(id)
        .test_support()
        .aria_label(value.clone())
        .flex_1()
        .flex_grow(weight)
        .min_w_0()
        .overflow_hidden()
        .flex()
        .items_center()
        .gap(space::SM)
        .text_size(text::small())
        .when(code, |d| d.font_family(mono(cx)))
        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
        .when_some(signal, |d, signal| d.child(ui::signal_dot(signal, cx)))
        .child(div().min_w_0().truncate().child(value))
}

fn field(
    label: &'static str,
    id: (&'static str, usize),
    value: String,
    signal: Option<Signal>,
    cx: &App,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(space::XXS)
        .child(
            div()
                .text_size(text::label())
                .text_color(theme(cx).muted)
                .child(label),
        )
        .child(
            div()
                .id(id)
                .test_support()
                .aria_label(value.clone())
                .flex()
                .items_center()
                .gap(space::SM)
                .when_some(signal, |d, signal| d.child(ui::signal_dot(signal, cx)))
                .child(value),
        )
}

impl Render for Review {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = self.narrow;
        let scope = Workspace::get(cx).scope().clone();
        let sets = self.queue(cx);
        let selected = sets
            .iter()
            .find(|s| {
                self.selected_scope.as_ref() == Some(scope.id())
                    && Some(&s.id) == self.selected.as_ref()
            })
            .or_else(|| sets.first())
            .cloned();
        if let Some(set) = &selected {
            let resource = acceptance::preview(cx, scope.clone(), set);
            if self
                .current
                .as_ref()
                .is_none_or(|c| c.rows.resource() != &resource)
            {
                self.release(cx);
                let run = acceptance::run(cx, scope.id(), &set.id);
                self.current = Some(Current {
                    scope: scope.clone(),
                    id: set.id.clone(),
                    rows: Interest::shared_view(resource, cx),
                    files: vec![],
                    diff: None,
                    restore: self
                        .selections
                        .get(&(scope.id().clone(), set.id.clone()))
                        .cloned(),
                    _run: cx.observe(&run, |_, _, cx| cx.notify()),
                    run,
                });
            }
            self.selected = Some(set.id.clone());
            self.selected_scope = Some(scope.id().clone());
        } else {
            self.release(cx);
        }
        self.sync_files(cx);
        if let Some((_, view)) = self
            .current
            .as_ref()
            .and_then(|current| current.diff.as_ref())
        {
            let view = view.clone();
            if view.read(cx).review_narrow() != Some(narrow) {
                view.update(cx, |view, cx| view.resize_review(narrow, cx));
            }
        }
        self.overlaps
            .retain(|id, _| sets.iter().any(|s| s.id == *id));
        for set in &sets {
            let resource = kernel::workset::overlaps(cx, &set.id);
            if self
                .overlaps
                .get(&set.id)
                .is_none_or(|i| i.resource() != &resource)
            {
                self.overlaps
                    .insert(set.id.clone(), Interest::shared_view(resource, cx));
            }
        }

        let t = theme(cx);
        let show_queue = sets.len() > 1;
        let at = sets
            .iter()
            .position(|s| Some(&s.id) == self.selected.as_ref())
            .map_or(0, |i| i + 1);
        let queue = show_queue.then(|| {
            let items: Vec<_> = sets
                .iter()
                .enumerate()
                .map(|(i, set)| {
                    let selected = self.selected.as_ref() == Some(&set.id);
                    let meta = data::session_signal(cx, Some(set));
                    let status = status_text(&meta);
                    let overlap = self
                        .overlaps
                        .get(&set.id)
                        .and_then(|o| o.loaded(cx))
                        .and_then(|o| o.value.as_ref())
                        .and_then(|o| o.iter().flat_map(|o| &o.paths).next())
                        .map(|path| format!("Overlap: {}", util::folder_name(path)));
                    let name = SharedString::from(set.name.clone());
                    let id = set.id.clone();
                    let merge_summary = acceptance::loaded_preview(cx, set).map(readiness::summary);
                    let mut tip_parts = vec![set.name.clone()];
                    if !meta.sub_left.is_empty() {
                        tip_parts.push(meta.sub_left.clone());
                    }
                    if let Some(o) = &overlap {
                        tip_parts.push(o.clone());
                    }
                    if let Some(s) = &merge_summary {
                        tip_parts.push(s.clone());
                    }
                    let tip = tip_parts.join("\n");
                    let has_overlap = overlap.is_some();
                    let has_summary = merge_summary.is_some();
                    let has_sub_left = !meta.sub_left.is_empty();
                    let has_sub = has_sub_left || has_overlap || has_summary;
                    ui::row(("review.session", i), selected, cx)
                        .test_support()
                        .aria_label(name.clone())
                        .aria_description(tip.clone())
                        .aria_selected(selected)
                        .flex_col()
                        .items_start()
                        .overflow_hidden()
                        .gap(space::XS)
                        .px(space::MD)
                        .py(space::SM)
                        .when(narrow, |r| r.flex_none().w(review::QUEUE))
                        .when(!narrow, |r| r.w_full())
                        .when(selected, |r| r.bg(t.selected))
                        .tooltip(move |w, cx| {
                            let tip = SharedString::from(tip.clone());
                            Tooltip::element(move |_, _| tip.clone().test_text(tip.clone()))
                                .build(w, cx)
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(space::SM)
                                .w_full()
                                .min_w_0()
                                .overflow_hidden()
                                .child(ui::signal_dot(meta.signal, cx))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.fg)
                                        .child(name),
                                )
                                .child(
                                    ui::signal_pill(
                                        ("review.status", i),
                                        meta.sub_right_signal.unwrap_or(Signal::Neutral),
                                        status.clone(),
                                        cx,
                                    )
                                    .test_support()
                                    .aria_label(status),
                                ),
                        )
                        .when(has_sub, |r| {
                            r.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(space::XS)
                                    .w_full()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .when(has_sub_left, |d| {
                                        d.child(
                                            div()
                                                .min_w_0()
                                                .when(has_summary && has_overlap, |s| {
                                                    s.max_w(relative(0.35))
                                                })
                                                .when(has_summary ^ has_overlap, |s| {
                                                    s.max_w(relative(0.5))
                                                })
                                                .truncate()
                                                .font_family(mono(cx))
                                                .text_size(text::label())
                                                .text_color(t.muted)
                                                .child(meta.sub_left),
                                        )
                                    })
                                    .when_some(merge_summary, |d, summary| {
                                        d.when(has_sub_left, |d| {
                                            d.child(
                                                div()
                                                    .flex_none()
                                                    .text_size(text::label())
                                                    .text_color(t.muted)
                                                    .child("·"),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id(("review.availability", i))
                                                .test_support()
                                                .aria_label(summary.clone())
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(text::label())
                                                .text_color(t.muted)
                                                .child(summary),
                                        )
                                    })
                                    .when_some(overlap, |d, overlap| {
                                        d.child(
                                            ui::signal_pill(
                                                ("review.overlap", i),
                                                Signal::Wait,
                                                overlap.clone(),
                                                cx,
                                            )
                                            .test_support()
                                            .aria_label(SharedString::from(overlap))
                                            .when(has_summary, |p| p.max_w(relative(0.4)))
                                            .when(!has_summary && has_sub_left, |p| {
                                                p.max_w(relative(0.5))
                                            }),
                                        )
                                    }),
                            )
                        })
                        .on_hint_click(
                            cx.listener(move |this, _, _, cx| this.select(Some(id.clone()), cx)),
                        )
                })
                .collect();

            let queue_head = format!("Queue · {at} of {}", sets.len());
            div()
                .id("review.queue")
                .test_support()
                .flex()
                .flex_col()
                .flex_none()
                .when(!narrow, |d| d.w(review::QUEUE).overflow_y_scroll())
                .when(narrow, |d| d.w_full())
                .p(space::SM)
                .gap(space::XS)
                .rounded(radius::PANEL)
                .bg(t.card)
                .child(
                    div()
                        .id("review.queue.header")
                        .test_support()
                        .aria_label(queue_head.clone())
                        .flex()
                        .items_center()
                        .px(space::MD)
                        .py(space::XS)
                        .text_size(text::small())
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(queue_head),
                )
                .child(
                    div()
                        .id("review.queue.items")
                        .flex()
                        .gap(space::XS)
                        .min_w_0()
                        .when(narrow, |d| d.overflow_x_scroll())
                        .when(!narrow, |d| d.flex_col())
                        .children(items),
                )
        });

        let hints = [
            ("review.rework", "Rework notes"),
            ("review.skip", "Move to end"),
            ("review.next", "Queue"),
        ]
        .into_iter()
        .filter(|(id, _)| (*id != "review.skip" && *id != "review.next") || show_queue)
        .filter(|(id, _)| *id != "review.rework" || !sets.is_empty())
        .map(|(id, label)| {
            let mut keys = vec![keymap::chord_for(id, cx)];
            if id == "review.next" {
                keys.push(keymap::chord_for("review.prev", cx));
            }
            div()
                .id(SharedString::from(format!("review.hint.{id}")))
                .test_support()
                .aria_label(label)
                .flex()
                .items_center()
                .gap(space::XS)
                .children(
                    keys.into_iter()
                        .filter(|k| !k.is_empty())
                        .map(|k| ui::kbd(k, cx)),
                )
                .child(label)
        });

        let (details, footer) = match &selected {
            Some(set) => self.details(set, sets.len(), narrow, cx),
            None => (
                div().child(ui::placeholder("No sessions to review.", cx)),
                None,
            ),
        };
        let footer = footer.map(|f| div().pt(space::MD).child(f).into_any_element());
        let this = cx.weak_entity();
        div()
            .id("review.page")
            .test_support()
            .aria_label("Review")
            .size_full()
            .p(space::MD)
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap(space::LG)
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(text::body())
                            .child("Review"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(space::LG)
                            .children(
                                hints.map(|h| h.text_size(text::small()).text_color(t.muted)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .when(narrow, |d| d.flex_col())
                    .gap(space::LG)
                    .on_prepaint(move |bounds, window, cx| {
                        if bounds.size.width <= px(0.) {
                            return;
                        }
                        let available = if show_queue {
                            bounds.size.width - review::QUEUE - space::LG
                        } else {
                            bounds.size.width
                        };
                        let next = available < review::detail_min();
                        if next != narrow {
                            window.defer(cx, move |_, cx| {
                                let _ = this.update(cx, |this, cx| {
                                    this.narrow = next;
                                    cx.notify();
                                });
                            });
                        }
                    })
                    .children(queue)
                    .child(
                        div()
                            .id("review.detail")
                            .test_support()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .child(ui::pinned(details, footer, cx)),
                    ),
            )
    }
}

fn status_text(meta: &data::SessionRowMeta) -> String {
    if meta.changed > 0 && meta.sub_right.starts_with('●') {
        format!("{} changed", meta.changed)
    } else {
        meta.sub_right.clone()
    }
}
