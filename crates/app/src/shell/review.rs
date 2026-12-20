mod details;
mod queue;
mod row;

use std::collections::HashMap;

use detached_core::sessions::acceptance::{Action, Row, Selection};
use detached_core::sessions::{ComparisonBase, Overlap, Workset};
use detached_core::types::{FileChange, Side};
use gpui_kit::base::{ElementExt, TestSupportExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, ClipboardItem, Context, Div, Entity, InteractiveElement,
    IntoElement, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder, px,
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
                cx.update(|cx| kernel::activity::say(error.to_string(), true, cx));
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
        let head = self.details_header(set, queue_len, cx);
        let resource = current.rows.read(cx);
        let loaded = current.rows.loaded(cx);
        let Some(rows) = resource.value.as_deref() else {
            return (
                div().flex().flex_col().gap(space::LG).child(head).child(
                    match loaded.and_then(|r| r.error.as_ref()) {
                        Some(error) => div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .child(ui::placeholder(error.to_string(), cx))
                            .child(details::refresh_button(
                                "review.retry",
                                "Retry",
                                !resource.loading(),
                                cx,
                            )),
                        None => div().child(ui::placeholder("Loading repository acceptance…", cx)),
                    },
                ),
                None,
            );
        };
        let running = current.run.read(cx).running;
        let online = current.online(cx);
        let merge_rows = current.merge_rows(cx);
        let availability = details::merge_availability(current, merge_rows, online, running, cx);
        let actions = self.details_actions(current, set, queue_len, rows, cx);
        let table = self.repo_table(current, rows, merge_rows.is_some(), cx);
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
            .child(details::availability_bar(availability, show_refreshing, cx))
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
        let display = row::RowDisplay::new(row, merge_known);
        let columns = row::columns(row, i, &display, cx);
        let extras = row::extras(current, row, i, &display, allow_check, cx);
        div()
            .id(("review.repo", i))
            .test_support()
            .flex()
            .flex_col()
            .gap(space::SM)
            .py(space::MD)
            .border_t_1()
            .border_color(t.line)
            .child(columns)
            .children(extras)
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
            cx.update(|cx| {
                kernel::activity::say(format!("Draft commit message: {error}"), true, cx)
            });
        }
    })
    .detach();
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

impl Review {
    fn sync_selection(
        &mut self,
        scope: &Scope,
        sets: &[Workset],
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Option<Workset> {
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
        for set in sets {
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
        selected
    }
}

impl Render for Review {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = self.narrow;
        let scope = Workspace::get(cx).scope().clone();
        let sets = self.queue(cx);
        let selected = self.sync_selection(&scope, &sets, narrow, cx);
        let show_queue = sets.len() > 1;
        let queue = self.queue_panel(&sets, narrow, cx);
        let header = queue::header(show_queue, !sets.is_empty(), cx);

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
            .child(header)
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
