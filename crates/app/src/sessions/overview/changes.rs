mod notes;

use std::collections::{HashMap, HashSet};

use detached_core::sessions::ComparisonBase;
use detached_core::types::{FileChange, InProgress, RepoInfo, RepoStatus, WorkingLineCounts};
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
};
use kernel::workspace::{Event, Workspace};
use kernel::{
    calls::Machine,
    diff_notes::Review,
    doc::Doc,
    repo::{Repo, compare_line_counts},
    resource::Interest,
};

use crate::files::{Compared, DiffDoc, DiffView, Side, compared, show_diff};
use crate::repos::status::CheckoutStatus;
use crate::{dock, util};
use ui::key_hints::HintClick;
use ui::theme::{control, mono, segment};
use ui::{self, Row, Signal, Status, space, text, theme};

use super::screens::screen_repos;
use super::sync_line;

struct Comparison {
    reference: String,
    base: String,
    files: Interest<Compared>,
    _loaded: Subscription,
}

pub(super) struct WorkingChanges {
    workspace: Option<String>,
    machine: Machine,
    session: String,
    active: bool,
    hide_detail: bool,
    selected: Option<DiffDoc>,
    diff: Option<Entity<DiffView>>,
    _diff: Option<Subscription>,
    review: Option<Review>,
    notes_open: bool,
    notes_destination: Option<(notes::Destination, String)>,
    notes_undo: Option<Vec<kernel::diff_notes::Note>>,
    draft: Option<notes::Draft>,
    comparisons: HashMap<String, Comparison>,
    counts: HashMap<String, (Side, Interest<WorkingLineCounts>)>,
    _workspace: Subscription,
}

impl WorkingChanges {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        let global = Workspace::global(cx);
        let observe = cx.observe(&global, |this: &mut Self, _, cx| this.sync(cx));
        let subscribe = cx.subscribe(&global, |this: &mut Self, _, event, cx| match event {
            Event::Status(_) => this.sync(cx),
            Event::Changed(_) => cx.notify(),
            _ => {}
        });
        let workspace = global.read(cx);
        let review = workspace
            .id()
            .map(|id| Review::new(id, workspace.session_id()));
        let mut this = Self {
            workspace: workspace.id().map(str::to_owned),
            machine: workspace.scope().id().machine.clone(),
            session: workspace.session_id().into(),
            active: false,
            hide_detail: false,
            selected: None,
            diff: None,
            _diff: None,
            review,
            notes_open: false,
            notes_destination: None,
            notes_undo: None,
            draft: None,
            comparisons: HashMap::new(),
            counts: HashMap::new(),
            _workspace: Subscription::join(observe, subscribe),
        };
        this.sync(cx);
        this
    }

    fn target_repos(&self, cx: &App) -> Vec<RepoInfo> {
        if !self.active {
            return vec![];
        }
        screen_repos(cx)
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
                self._diff = None;
                self.selected = None;
                self.comparisons.clear();
                self.counts.clear();
            }
            return;
        }
        let repos: Vec<_> = screen_repos(cx).into_iter().map(|r| r.path).collect();
        let bases: HashMap<_, _> = work
            .sessions()
            .iter()
            .find(|set| set.id == self.session)
            .into_iter()
            .flat_map(|set| &set.members)
            .filter(|member| repos.contains(&member.path))
            .filter_map(|member| match member.base_ref() {
                ComparisonBase::Selected {
                    reference,
                    sha: Ok(sha),
                } => Some((member.path.clone(), (reference, sha))),
                _ => None,
            })
            .collect();
        self.comparisons.retain(|repo, comparison| {
            bases
                .get(repo)
                .is_some_and(|(_, sha)| sha == &comparison.base)
        });
        for (repo, (reference, base)) in bases {
            self.comparisons.entry(repo.clone()).or_insert_with(|| {
                let files = compared(cx, &repo, &base);
                let loaded = cx.observe(&files, |this, _, cx| this.sync(cx));
                Comparison {
                    reference,
                    base,
                    files: Interest::new(files, cx),
                    _loaded: loaded,
                }
            });
        }
        let mut next = None;
        let mut first = None;
        self.counts.retain(|repo, _| repos.contains(repo));
        for repo in repos {
            let changes = self.files(&repo, cx);
            let Some((doc, _)) = changes.first() else {
                self.counts.remove(&repo);
                continue;
            };
            if self
                .counts
                .get(&repo)
                .is_none_or(|(side, _)| side != &doc.left)
            {
                let base = match &doc.left {
                    Side::Rev { rev } => Some(rev.clone()),
                    _ => None,
                };
                let counts = compare_line_counts(cx, &repo, base);
                self.counts
                    .insert(repo.clone(), (doc.left.clone(), Interest::view(counts, cx)));
            }
            if first.is_none() {
                first = Some(doc.clone());
            }
            if let Some(selected) = &self.selected
                && let Some((doc, _)) = changes
                    .into_iter()
                    .find(|(doc, _)| doc.repo == selected.repo && doc.path == selected.path)
            {
                next = Some(doc);
            }
        }
        let next = next.or(first);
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
                let view = cx.new(|cx| DiffView::new(doc, options, cx));
                self._diff = Some(cx.observe(&view, |_, _, cx| cx.notify()));
                self.diff = Some(view);
            }
            (None, _) => {
                self.diff = None;
                self._diff = None;
            }
        }
        self.annotate(cx);
        cx.notify();
    }

    pub(super) fn select_row(&mut self, row_id: &str, cx: &mut Context<Self>) {
        let unhide = std::mem::take(&mut self.hide_detail);
        let Some((repo, path)) = row_id.split_once('\0') else {
            if unhide {
                cx.notify();
            }
            return;
        };
        let found = self
            .files(repo, cx)
            .into_iter()
            .find(|(doc, _)| doc.path == path)
            .map(|(doc, _)| doc);
        if let Some(doc) = found
            && self.selected.as_ref() != Some(&doc)
        {
            self.select(Some(doc), cx);
        } else if unhide {
            cx.notify();
        }
    }

    pub(super) fn show_empty(&mut self, cx: &mut Context<Self>) {
        if !self.hide_detail {
            self.hide_detail = true;
            cx.notify();
        }
    }

    pub(super) fn raise(&self, cx: &App) {
        if let Some(diff) = &self.diff {
            diff.read(cx).raise(cx);
        }
    }

    fn shared_branch<'a>(&self, work: &'a Workspace) -> Option<&'a str> {
        work.sessions()
            .iter()
            .find(|set| set.id == self.session)
            .and_then(super::super::shared_branch)
    }

    fn repo_branch(status: &RepoStatus, shared: Option<&str>) -> Option<String> {
        match &status.branch {
            Some(branch) if Some(branch.as_str()) != shared => Some(branch.clone()),
            None => status
                .head
                .as_deref()
                .map(|sha| format!("Detached at {}", sha.get(..8).unwrap_or(sha))),
            _ => None,
        }
    }

    fn base_label(&self, repo: &str, cx: &App) -> Option<String> {
        let comp = self.comparisons.get(repo)?;
        comp.files.loaded(cx)?.value.as_ref()?;
        Some(format!("{} → worktree", comp.reference))
    }

    fn files(&self, repo: &str, cx: &App) -> Vec<(DiffDoc, FileChange)> {
        let status = Repo::get(cx, repo).and_then(Repo::status);
        let working = status.map_or(&[][..], |s| &s.changes);
        let mut seen = HashSet::new();
        let Some(comparison) = self.comparisons.get(repo) else {
            return working
                .iter()
                .filter(|c| seen.insert(&c.path))
                .map(|c| (diff_doc(repo, c, &Side::Head), c.clone()))
                .collect();
        };
        let Some((base, compared)) = comparison.files.loaded(cx).and_then(|r| r.value.as_ref())
        else {
            return vec![];
        };
        let left = Side::Rev {
            rev: base.merge_base.clone(),
        };
        working
            .iter()
            .filter(|c| c.conflicted || c.index == '?')
            .chain(compared)
            .filter(|c| seen.insert(&c.path))
            .map(|c| (diff_doc(repo, c, &left), c.clone()))
            .collect()
    }

    fn line_counts(&self, doc: &DiffDoc, cx: &App) -> Option<Option<(usize, usize)>> {
        self.counts
            .get(&doc.repo)
            .and_then(|(_, counts)| counts.loaded(cx))
            .filter(|r| !r.loading() && r.error.is_none())
            .and_then(|r| r.value.as_ref()?.get(&doc.path).copied())
    }

    pub(super) fn rows(&self, repo_filter: Option<&str>, cx: &App) -> Vec<Row> {
        let repos = self.target_repos(cx);
        let multi = repo_filter.is_none() && repos.len() > 1;
        let mut all: Vec<(String, DiffDoc, FileChange)> = Vec::new();
        for repo in &repos {
            if repo_filter.is_some_and(|f| f != repo.path) {
                continue;
            }
            for (doc, change) in self.files(&repo.path, cx) {
                all.push((repo.name.clone(), doc, change));
            }
        }
        let ql_items: Vec<_> = all
            .iter()
            .map(
                |(repo_name, doc, c)| crate::shell::popups::QuickLookItem::Diff {
                    doc: doc.clone(),
                    repo_name: repo_name.clone(),
                    status: Some(util::status_of(c)),
                },
            )
            .collect();
        all.into_iter()
            .enumerate()
            .map(|(idx, (repo_name, doc, change))| {
                let st = util::status_of(&change);
                let label = match &doc.orig_path {
                    Some(old) => format!("{old} → {}", doc.path),
                    None => doc.path.clone(),
                };
                let meta = match self.line_counts(&doc, cx) {
                    Some(Some((added, deleted))) => format!("+{added} −{deleted}"),
                    Some(None) => "Binary".into(),
                    None => status_code(st).into(),
                };
                let open_doc = doc.clone();
                let menu_doc = doc.clone();
                let items = ql_items.clone();
                let mut row = Row::new(label)
                    .id(format!("{}\0{}", doc.repo, doc.path))
                    .meta(meta)
                    .search(format!("{repo_name} {}", doc.path))
                    .signal(status_signal(st))
                    .open(move |window, cx| {
                        ui::overlay::close(window, cx);
                        show_diff(cx, open_doc.clone(), true);
                    })
                    .peek(move |window, cx| {
                        crate::shell::popups::open_quick_look(items.clone(), idx, None, window, cx);
                    })
                    .menu(move |cx| crate::files::change_menu(menu_doc.clone(), st, cx));
                if multi {
                    row = row.detail(repo_name);
                }
                row
            })
            .collect()
    }

    fn body(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let work = Workspace::get(cx);
        let offline = !work.scope().is_connected();
        let repos = self.target_repos(cx);
        let shared = self.shared_branch(work);

        if !self.hide_detail
            && let (Some(doc), Some(diff)) = (self.selected.clone(), self.diff.clone())
        {
            let repo_name = work.name_of(&doc.repo).to_string();
            let base = self
                .base_label(&doc.repo, cx)
                .unwrap_or_else(|| "HEAD → worktree".into());
            let name = util::base_name(&doc.path).to_string();
            let dir = util::dir_name(&doc.path).to_string();
            let path_tip: SharedString = format!(
                "{repo_name}/{}",
                ui::change_tip(&doc.path, doc.orig_path.as_deref())
            )
            .into();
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
                    .flex_none()
                    .whitespace_nowrap()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child("Binary")
                    .into_any_element(),
            });
            let open_doc = doc.clone();
            let full = ui::titled(
                ui::quiet_button("overview.fullDiff", "Open full diff", cx)
                    .h(segment::height())
                    .px(space::SM),
                "Alt-click to open beside",
            )
            .test_support()
            .aria_label("Open full diff")
            .aria_description("Alt-click to open beside")
            .on_hint_click(move |e, w, cx| {
                ui::overlay::close(w, cx);
                if e.modifiers().alt {
                    dock::open_beside(Doc::Diff(open_doc.clone()), true, true, w, cx);
                } else {
                    show_diff(cx, open_doc.clone(), true);
                }
            });
            let controls = diff.read(cx).controls(diff.downgrade(), true, cx);
            let state = CheckoutStatus::read(&doc.repo, cx).value().and_then(|st| {
                let branch = Self::repo_branch(st, shared);
                self.state_line(0, st, &branch, cx)
            });
            let tip_el = |tip: SharedString| {
                move |w: &mut Window, cx: &mut App| {
                    let tip = tip.clone();
                    Tooltip::element(move |_, _| tip.clone().test_text(tip.clone())).build(w, cx)
                }
            };
            let base_tip: SharedString = base.clone().into();
            let bar = div()
                .id("room.changes.bar")
                .test_support()
                .flex()
                .flex_none()
                .min_w_0()
                .overflow_hidden()
                .items_center()
                .justify_between()
                .gap(space::SM)
                .h(control::height() + space::XS)
                .px(space::LG)
                .border_b_1()
                .border_color(t.line)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .items_center()
                        .gap(space::SM)
                        .child(
                            div()
                                .id("room.changes.repo")
                                .test_support()
                                .aria_label(repo_name.clone())
                                .min_w_0()
                                .map(|mut d| {
                                    d.style().flex_shrink = Some(3.);
                                    d
                                })
                                .truncate()
                                .text_size(text::small())
                                .text_color(t.muted)
                                .tooltip(tip_el(path_tip.clone()))
                                .child(repo_name),
                        )
                        .child(
                            div()
                                .id("room.changes.path")
                                .test_support()
                                .aria_label(name.clone())
                                .aria_description(path_tip.clone())
                                .min_w_0()
                                .truncate()
                                .text_size(text::small())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.fg)
                                .tooltip(tip_el(path_tip.clone()))
                                .child(name),
                        )
                        .when(!dir.is_empty(), |d| {
                            d.child(
                                div()
                                    .id("room.changes.dir")
                                    .min_w_0()
                                    .map(|mut d| {
                                        d.style().flex_shrink = Some(3.);
                                        d
                                    })
                                    .truncate()
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .tooltip(tip_el(path_tip.clone()))
                                    .child(dir),
                            )
                        })
                        .child(
                            div()
                                .id("room.base")
                                .test_support()
                                .aria_label(base.clone())
                                .min_w_0()
                                .map(|mut d| {
                                    d.style().flex_shrink = Some(2.);
                                    d
                                })
                                .truncate()
                                .font_family(mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .tooltip(tip_el(base_tip))
                                .child(base),
                        )
                        .children(stats),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::XS)
                        .children(controls)
                        .child(full),
                );
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .child(bar)
                .when_some(state, |d, s| {
                    d.child(div().px(space::LG).pt(space::XS).child(s))
                })
                .child(
                    div()
                        .id("room.changes.diff")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .child(diff),
                );
        }

        let mut pending = false;
        let mut unavailable = false;
        let mut checked = 0;
        let mut states = Vec::new();
        for (i, repo) in repos.iter().enumerate() {
            let read = CheckoutStatus::read(&repo.path, cx);
            let comparison = self.comparisons.get(&repo.path);
            let compared = comparison.and_then(|c| c.files.loaded(cx));
            let failed = matches!(read, CheckoutStatus::Failed(_))
                || compared.is_some_and(|r| r.error.is_some() && !r.loading());
            let complete = read.checked().is_some()
                && (comparison.is_none()
                    || compared
                        .is_some_and(|r| !r.loading() && r.error.is_none() && r.value.is_some()));
            checked += usize::from(complete);
            unavailable |= failed;
            pending |= !complete && !failed;
            if let Some(status) = read.value() {
                let branch = Self::repo_branch(status, shared);
                if let Some(line) = self.state_line(i, status, &branch, cx) {
                    states.push(line);
                }
            }
        }
        let total_repos = repos.len();
        let note = if offline {
            Some(("overview.changeUnavailable", "Host offline"))
        } else if unavailable {
            let text = if pending {
                "Some changes are unavailable · Loading remaining changes…"
            } else {
                "Some changes are unavailable"
            };
            Some(("overview.changeUnavailable", text))
        } else if pending {
            Some(("overview.changePending", "Loading changes…"))
        } else if total_repos == 0 {
            Some(("overview.changeNote", "No active worktrees"))
        } else if checked == total_repos {
            Some(("overview.changeNote", "No changes"))
        } else {
            None
        };
        let note_el = note.map(|(id, note)| {
            let note: SharedString = if checked > 0 && checked < total_repos {
                format!("{note} · {checked}/{total_repos} checked").into()
            } else {
                note.into()
            };
            div()
                .id(id)
                .test_support()
                .aria_label(note.clone())
                .text_size(text::body())
                .text_color(t.muted)
                .child(note)
        });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p(space::XL)
            .gap(space::SM)
            .children(note_el)
            .children(states)
    }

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
            .size_full()
            .min_w_0()
            .min_h_0()
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| this.raise(cx)))
            .child(self.body(cx))
            .children(self.review_footer(window, cx))
    }
}

pub(super) fn status_signal(st: Status) -> Signal {
    match st {
        Status::Added | Status::Untracked => Signal::Ready,
        Status::Modified | Status::Renamed => Signal::Wait,
        Status::Deleted | Status::Conflict => Signal::Fail,
    }
}

pub(super) fn status_code(st: Status) -> &'static str {
    match st {
        Status::Added => "A",
        Status::Modified => "M",
        Status::Deleted => "D",
        Status::Renamed => "R",
        Status::Untracked => "?",
        Status::Conflict => "U",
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

fn diff_doc(repo: &str, change: &FileChange, left: &Side) -> DiffDoc {
    DiffDoc {
        repo: repo.into(),
        path: change.path.clone(),
        orig_path: change.orig_path.clone(),
        left: left.clone(),
        right: Side::Worktree,
    }
}

fn plural(n: usize, one: &'static str, many: &'static str) -> &'static str {
    if n == 1 { one } else { many }
}
