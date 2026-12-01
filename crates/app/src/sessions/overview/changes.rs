mod notes;

use std::collections::{HashMap, HashSet};

use detached_core::types::{FileChange, InProgress, RepoStatus, WorkingLineCounts};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::workspace::{Event, Workspace};
use kernel::{
    calls::Machine,
    diff_notes::Review,
    doc::Doc,
    repo::{Repo, working_line_counts},
    resource::Interest,
};

use crate::files::{DiffDoc, DiffView, Side, show_diff};
use crate::ui::theme::{mono, room, segment};
use crate::ui::{self, radius, space, text, theme};
use crate::{dock, keymap, util};

use super::sync_line;
use crate::ui::key_hints::HintClick;

pub(super) struct WorkingChanges {
    focus: FocusHandle,
    workspace: Option<String>,
    machine: Machine,
    session: String,
    active: bool,
    repo_filter: Option<String>,
    selected: Option<DiffDoc>,
    diff: Option<Entity<DiffView>>,
    review: Option<Review>,
    notes_open: bool,
    draft: Option<notes::Draft>,
    counts: HashMap<String, Interest<WorkingLineCounts>>,
    _workspace: Subscription,
}

impl WorkingChanges {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        let global = Workspace::global(cx);
        let observe = cx.observe(&global, |this: &mut Self, _, cx| this.sync(cx));
        let subscribe = cx.subscribe(&global, |this: &mut Self, _, event, cx| {
            if let Event::Status(_) = event {
                this.sync(cx);
            }
        });
        let workspace = global.read(cx);
        let review = workspace
            .id()
            .map(|id| Review::new(id, workspace.session_id()));
        let mut this = Self {
            focus: cx.focus_handle(),
            workspace: workspace.id().map(str::to_owned),
            machine: workspace.scope().id().machine.clone(),
            session: workspace.session_id().into(),
            active: false,
            repo_filter: None,
            selected: None,
            diff: None,
            review,
            notes_open: false,
            draft: None,
            counts: HashMap::new(),
            _workspace: Subscription::join(observe, subscribe),
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let work = Workspace::get(cx);
        let active = work.scope().id().machine == self.machine
            && work.id() == self.workspace.as_deref()
            && work.session_id() == self.session;
        if !active {
            if self.active {
                self.active = false;
                self.diff = None;
                self.counts.clear();
            }
            return;
        }
        let members = work.session_repos();
        if self
            .repo_filter
            .as_ref()
            .is_some_and(|p| !members.iter().any(|r| r.path == *p))
        {
            self.repo_filter = None;
        }
        let changes = |repo: &str| {
            Repo::get(cx, repo)
                .and_then(Repo::status)
                .map_or(&[][..], |s| &s.changes)
        };
        let dirty: HashSet<_> = members
            .iter()
            .filter(|r| {
                Repo::get(cx, &r.path)
                    .and_then(Repo::status)
                    .is_some_and(|s| s.head.is_some() && !s.changes.is_empty())
            })
            .map(|r| r.path.clone())
            .collect();
        let filter = self.repo_filter.as_deref();
        let next = self
            .selected
            .as_ref()
            .filter(|d| {
                filter.is_none_or(|f| f == d.repo) && members.iter().any(|r| r.path == d.repo)
            })
            .and_then(|d| {
                let change = changes(&d.repo).iter().find(|c| c.path == d.path)?;
                Some(diff_doc(&d.repo, change))
            })
            .or_else(|| {
                members
                    .iter()
                    .filter(|r| filter.is_none_or(|f| f == r.path))
                    .find_map(|r| changes(&r.path).first().map(|c| diff_doc(&r.path, c)))
            });
        self.counts.retain(|path, _| dirty.contains(path));
        for path in dirty {
            self.counts.entry(path.clone()).or_insert_with(|| {
                let counts = working_line_counts(cx, &path);
                Interest::view(counts, cx)
            });
        }
        let entered = !self.active;
        self.active = true;
        if entered || self.selected != next {
            self.select(next, cx);
        }
        cx.notify();
    }

    fn select(&mut self, doc: Option<DiffDoc>, cx: &mut Context<Self>) {
        self.selected = doc.clone();
        match (doc, &self.diff) {
            (Some(doc), Some(view)) => view.update(cx, |v, cx| v.show(doc, cx)),
            (Some(doc), None) => {
                let options = self.review_options(cx);
                self.diff = Some(cx.new(|cx| DiffView::new(doc, options, cx)));
            }
            (None, _) => self.diff = None,
        }
        self.annotate(cx);
        cx.notify();
    }

    /// F7 and Shift+F7 step through this lens's diff over any other tab's.
    pub(super) fn raise(&self, cx: &App) {
        if let Some(diff) = &self.diff {
            diff.read(cx).raise(cx);
        }
    }

    /// The repo whose files are listed: the chosen one, else the selected file's.
    fn shown_repo(&self) -> Option<&str> {
        self.repo_filter
            .as_deref()
            .or(self.selected.as_ref().map(|d| d.repo.as_str()))
    }

    fn line_counts(&self, doc: &DiffDoc, cx: &App) -> Option<Option<(usize, usize)>> {
        self.counts
            .get(&doc.repo)
            .and_then(|counts| counts.loaded(cx))
            .filter(|r| !r.loading() && r.error.is_none())
            .and_then(|r| r.value.as_ref()?.get(&doc.path).copied())
    }

    fn file(
        &self,
        doc: DiffDoc,
        change: &FileChange,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let selected = self.selected.as_ref() == Some(&doc);
        let path = match &doc.orig_path {
            Some(old) => format!("{old} → {}", doc.path),
            None => doc.path.clone(),
        };
        let stats = self.line_counts(&doc, cx).map(|counts| match counts {
            Some((added, deleted)) => div()
                .id(SharedString::from(format!(
                    "overview.lines.{}/{}",
                    doc.repo, doc.path
                )))
                .test_support()
                .aria_label(format!(
                    "{added} {}, {deleted} {}",
                    plural(added, "addition", "additions"),
                    plural(deleted, "deletion", "deletions"),
                ))
                .flex()
                .flex_none()
                .gap(space::XS)
                .font_family(mono(cx))
                .text_size(text::label())
                .child(div().text_color(t.added).child(format!("+{added}")))
                .child(div().text_color(t.deleted).child(format!("−{deleted}")))
                .into_any_element(),
            None => div()
                .text_size(text::label())
                .text_color(t.muted)
                .child("Binary")
                .into_any_element(),
        });
        let tip = path.clone();
        ui::pressable(SharedString::from(format!(
            "overview.file.{}/{}",
            doc.repo, doc.path
        )))
        .test_support()
        .role(Role::Button)
        .aria_label(path.clone())
        .aria_selected(selected)
        .w_full()
        .min_w_0()
        .flex_none()
        .h(room::row())
        .gap(space::SM)
        .px(space::MD)
        .rounded(radius::ITEM)
        .cursor_pointer()
        .when(selected, |d| d.bg(t.active_bg).shadow(vec![ui::marker(cx)]))
        .when(!selected, |d| d.hover(|s| s.bg(t.hover)))
        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
        .child(ui::status(util::status_of(change), cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(mono(cx))
                .text_size(text::small())
                .text_color(t.fg)
                .child(path),
        )
        .children(stats)
        .on_hint_click(cx.listener(move |this, e: &gpui_kit::ClickEvent, w, cx| {
            w.focus(&this.focus, cx);
            if e.modifiers().alt {
                dock::open_beside(Doc::Diff(doc.clone()), true, true, w, cx);
            } else if this.selected.as_ref() != Some(&doc) {
                this.select(Some(doc.clone()), cx);
            }
        }))
    }

    fn on_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return;
        }
        let Some(repo) = self.shown_repo().map(str::to_owned) else {
            return;
        };
        let name = Workspace::get(cx).name_of(&repo).to_string();
        let Some(status) = Repo::get(cx, &repo).and_then(Repo::status) else {
            return;
        };
        let mut seen = HashSet::new();
        let all: Vec<_> = status
            .changes
            .iter()
            .filter(|c| seen.insert(&c.path))
            .map(|c| (diff_doc(&repo, c), util::status_of(c)))
            .collect();
        if all.is_empty() {
            return;
        }
        let idx = self
            .selected
            .as_ref()
            .and_then(|s| all.iter().position(|(d, _)| d == s))
            .unwrap_or(0);
        match e.keystroke.key.as_str() {
            "space" => {
                let docs: Vec<DiffDoc> = all.iter().map(|(d, _)| d.clone()).collect();
                let items = all
                    .into_iter()
                    .map(|(doc, st)| crate::shell::popups::QuickLookItem::Diff {
                        doc,
                        repo_name: name.clone(),
                        status: Some(st),
                    })
                    .collect();
                let weak = cx.weak_entity();
                let on_select =
                    std::rc::Rc::new(move |next: usize, _: &mut Window, cx: &mut App| {
                        if let Some(doc) = docs.get(next).cloned() {
                            weak.update(cx, |this, cx| this.select(Some(doc), cx)).ok();
                        }
                    });
                crate::shell::popups::open_quick_look(items, idx, Some(on_select), w, cx);
                cx.stop_propagation();
            }
            "down" | "up" => {
                let next = if e.keystroke.key == "down" {
                    (idx + 1).min(all.len() - 1)
                } else {
                    idx.saturating_sub(1)
                };
                self.select(Some(all[next].0.clone()), cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn body(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let mut pending = false;
        let mut unavailable = false;
        let work = Workspace::get(cx);
        let shared = work
            .sessions()
            .iter()
            .find(|set| set.id == self.session)
            .and_then(super::super::shared_branch);
        let mut groups = vec![];
        for repo in work.session_repos().iter().filter(|_| self.active) {
            match Repo::get(cx, &repo.path).and_then(|r| r.status.as_ref()) {
                Some(Ok(status)) => {
                    let branch = match &status.branch {
                        Some(branch) if Some(branch.as_str()) != shared => Some(branch.clone()),
                        None => status
                            .head
                            .as_deref()
                            .map(|sha| format!("Detached at {}", sha.get(..8).unwrap_or(sha))),
                        _ => None,
                    };
                    if status.changes.is_empty()
                        && status.ahead == 0
                        && status.behind == 0
                        && !status.upstream_gone
                        && status.in_progress.is_none()
                        && branch.is_none()
                    {
                        continue;
                    }
                    let mut seen = HashSet::new();
                    let files: Vec<_> = status
                        .changes
                        .iter()
                        .filter(|c| seen.insert(&c.path))
                        .collect();
                    groups.push((repo, status, branch, files));
                }
                Some(Err(_)) => unavailable = true,
                None => pending = true,
            }
        }
        let total: usize = groups.iter().map(|g| g.3.len()).sum();
        let shown = self
            .shown_repo()
            .and_then(|p| groups.iter().position(|g| g.0.path == p))
            .unwrap_or(0);
        let chips = groups.iter().enumerate().map(|(i, (repo, _, _, files))| {
            let on = i == shown;
            let (added, deleted) = files
                .iter()
                .filter_map(|c| self.line_counts(&diff_doc(&repo.path, c), cx).flatten())
                .fold((0, 0), |(a, d), (x, y)| (a + x, d + y));
            let label = format!(
                "{} · {} {}",
                repo.name,
                files.len(),
                plural(files.len(), "file", "files")
            );
            let path = repo.path.clone();
            ui::pressable(SharedString::from(format!("room.changes.repo.{i}")))
                .test_support()
                .role(Role::Button)
                .aria_label(label.clone())
                .aria_selected(on)
                .flex_none()
                .h(room::chip())
                .gap(space::SM)
                .px(space::MD)
                .rounded(radius::ITEM)
                .text_size(text::label())
                .font_weight(if on {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if on { t.fg } else { t.muted })
                .bg(if on { t.active_bg } else { t.card })
                .when(on, |d| d.shadow(vec![ui::marker(cx)]))
                .when(!on, |d| d.hover(|s| s.bg(t.card_hover).text_color(t.fg)))
                .child(label)
                .when(added + deleted > 0, |d| {
                    d.child(
                        div()
                            .flex()
                            .gap(space::XS)
                            .font_family(mono(cx))
                            .child(div().text_color(t.added).child(format!("+{added}")))
                            .child(div().text_color(t.deleted).child(format!("−{deleted}"))),
                    )
                })
                .on_hint_click(cx.listener(move |this, _, _, cx| {
                    this.repo_filter = Some(path.clone());
                    this.sync(cx);
                }))
        });
        let full = self.selected.clone().map(|doc| {
            ui::titled(
                ui::quiet_button("overview.fullDiff", "Open full diff", cx).h(segment::height()),
                "Alt-click to open beside",
            )
            .test_support()
            .aria_label("Open full diff")
            .aria_description("Alt-click to open beside")
            .on_hint_click(move |e, w, cx| {
                if e.modifiers().alt {
                    dock::open_beside(Doc::Diff(doc.clone()), true, true, w, cx);
                } else {
                    show_diff(cx, doc.clone(), true);
                }
            })
        });
        let keys = ["diff.next", "diff.prev"]
            .map(|id| keymap::chord_for(id, cx))
            .into_iter()
            .filter(|c| !c.is_empty() && self.selected.is_some())
            .map(|c| ui::kbd(c, cx));
        let bar = div()
            .id("room.changes.repos")
            .test_support()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(space::SM)
            .px(space::LG)
            .py(space::SM)
            .border_b_1()
            .border_color(t.line)
            .children(chips)
            .child(div().flex_1())
            .children(keys)
            .children(full);
        let notes = [
            (
                pending,
                "overview.changePending",
                "Loading worktree status…",
            ),
            (
                unavailable,
                "overview.changeUnavailable",
                "Some worktree statuses are unavailable",
            ),
            (
                total == 0 && !pending && !unavailable,
                "overview.changeNote",
                "No working changes",
            ),
        ]
        .into_iter()
        .filter(|(show, ..)| *show)
        .map(|(_, id, note)| {
            div()
                .id(id)
                .test_support()
                .aria_label(note)
                .text_size(text::small())
                .text_color(t.muted)
                .child(note)
        });
        let group = groups.get(shown);
        let state =
            group.and_then(|(_, status, branch, _)| self.state_line(shown, status, branch, cx));
        let rows = group.map(|(repo, _, _, files)| {
            files
                .iter()
                .map(|c| self.file(diff_doc(&repo.path, c), c, cx))
                .collect::<Vec<_>>()
        });
        let diff = self.diff.clone().filter(|_| self.selected.is_some());
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .when(!groups.is_empty(), |d| d.child(bar))
            .child(
                div()
                    .id("room.changes.focus")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .flex()
                    .flex_none()
                    .flex_col()
                    .gap(space::XXS)
                    .max_h(room::DIFF_MIN / 2.)
                    .overflow_y_scroll()
                    .px(space::LG)
                    .py(space::SM)
                    .children(notes)
                    .children(state)
                    .children(rows.into_iter().flatten()),
            )
            .children(diff.map(|view| {
                div()
                    .id("room.changes.diff")
                    .test_support()
                    .flex_1()
                    .min_h(room::DIFF_MIN)
                    .border_t_1()
                    .border_color(t.line)
                    .overflow_hidden()
                    .child(view)
            }))
    }

    /// The shown repo's branch, sync and operation, when it has any to tell.
    fn state_line(
        &self,
        i: usize,
        status: &RepoStatus,
        branch: &Option<String>,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let t = theme(cx);
        let sync = sync_line(status);
        let op = status.in_progress.as_ref().map(operation);
        (branch.is_some() || sync.is_some() || op.is_some()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(space::MD)
                .pb(space::XS)
                .text_size(text::label())
                .text_color(t.muted)
                .when_some(branch.clone(), |d, branch| {
                    d.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(mono(cx))
                            .child(branch),
                    )
                })
                .when_some(sync, |d, sync| {
                    d.child(
                        div()
                            .id(("overview.changeSync", i))
                            .test_support()
                            .aria_label(sync.clone())
                            .child(sync),
                    )
                })
                .when_some(op, |d, op| d.child(div().text_color(t.wait).child(op)))
        })
    }
}

impl Render for WorkingChanges {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| this.raise(cx)))
            .child(self.body(cx))
            .children(self.review_footer(window, cx))
    }
}

fn operation(op: &InProgress) -> &'static str {
    match op {
        InProgress::Merge => "MERGING",
        InProgress::Rebase => "REBASING",
        InProgress::CherryPick => "CHERRY-PICKING",
        InProgress::Revert => "REVERTING",
        InProgress::Bisect => "BISECTING",
    }
}

fn diff_doc(repo: &str, change: &FileChange) -> DiffDoc {
    DiffDoc {
        repo: repo.into(),
        path: change.path.clone(),
        orig_path: change.orig_path.clone(),
        left: Side::Head,
        right: Side::Worktree,
    }
}

fn plural(n: usize, one: &'static str, many: &'static str) -> &'static str {
    if n == 1 { one } else { many }
}
