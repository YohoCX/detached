mod notes;

use std::collections::{HashMap, HashSet};

use detached_core::sessions::ComparisonBase;
use detached_core::types::{FileChange, InProgress, RepoStatus, WorkingLineCounts};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder,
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
use crate::{dock, keymap, util};
use ui::theme::{mono, room, segment};
use ui::{self, radius, space, text, theme};

use super::sync_line;
use ui::key_hints::HintClick;

struct Comparison {
    base: String,
    files: Interest<Compared>,
    _loaded: Subscription,
}

pub(super) struct WorkingChanges {
    focus: FocusHandle,
    workspace: Option<String>,
    machine: Machine,
    session: String,
    active: bool,
    repo_filter: Option<String>,
    selected: Option<DiffDoc>,
    /// The selection is the first file, not the user's pick: it follows the repos as they load.
    auto: bool,
    diff: Option<Entity<DiffView>>,
    scroll: ScrollHandle,
    header_items: usize,
    /// An arrow key moved the selection: the next render scrolls it into view.
    reveal: bool,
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
            focus: cx.focus_handle(),
            workspace: workspace.id().map(str::to_owned),
            machine: workspace.scope().id().machine.clone(),
            session: workspace.session_id().into(),
            active: false,
            repo_filter: None,
            selected: None,
            auto: true,
            diff: None,
            scroll: ScrollHandle::new(),
            header_items: 0,
            reveal: false,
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

    fn sync(&mut self, cx: &mut Context<Self>) {
        let work = Workspace::get(cx);
        let active = work.scope().id().machine == self.machine
            && work.id() == self.workspace.as_deref()
            && work.session_id() == self.session;
        if !active {
            if self.active {
                self.active = false;
                self.diff = None;
                self.comparisons.clear();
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
        let repos: Vec<_> = members.iter().map(|r| r.path.clone()).collect();
        let bases: HashMap<_, _> = work
            .sessions()
            .iter()
            .find(|set| set.id == self.session)
            .into_iter()
            .flat_map(|set| &set.members)
            .filter(|member| repos.contains(&member.path))
            .filter_map(|member| match member.base_ref() {
                ComparisonBase::Selected { sha: Ok(sha), .. } => Some((member.path.clone(), sha)),
                _ => None,
            })
            .collect();
        self.comparisons
            .retain(|repo, comparison| bases.get(repo) == Some(&comparison.base));
        for (repo, base) in bases {
            self.comparisons.entry(repo.clone()).or_insert_with(|| {
                let files = compared(cx, &repo, &base);
                let loaded = cx.observe(&files, |this, _, cx| this.sync(cx));
                Comparison {
                    base,
                    files: Interest::new(files, cx),
                    _loaded: loaded,
                }
            });
        }
        let filter = self.repo_filter.as_deref();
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
            if filter.is_none_or(|f| f == repo) {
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
        }
        let auto = self.auto || next.is_none();
        let next = if auto { first } else { next };
        let entered = !self.active;
        self.active = true;
        if entered || self.selected != next {
            self.select(next, cx);
        }
        self.auto = auto;
        cx.notify();
    }

    fn select(&mut self, doc: Option<DiffDoc>, cx: &mut Context<Self>) {
        self.selected = doc.clone();
        self.auto = false;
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

    /// The repo whose changes are shown: the chosen one, else the selected file's or first active group.
    pub(super) fn shown_repo(&self, cx: &App) -> Option<String> {
        if let Some(repo) = self
            .repo_filter
            .as_ref()
            .or(self.selected.as_ref().map(|d| &d.repo))
        {
            return Some(repo.clone());
        }
        if !self.active {
            return None;
        }
        let work = Workspace::get(cx);
        let shared = self.shared_branch(work);
        work.session_repos().iter().find_map(|repo| {
            let status = CheckoutStatus::read(&repo.path, cx).value()?;
            let branch = Self::repo_branch(status, shared);
            let files = self.files(&repo.path, cx);
            Self::has_activity(status, &branch, &files).then(|| repo.path.clone())
        })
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

    fn has_activity(
        status: &RepoStatus,
        branch: &Option<String>,
        files: &[(DiffDoc, FileChange)],
    ) -> bool {
        !files.is_empty()
            || status.ahead != 0
            || status.behind != 0
            || status.upstream_gone
            || status.in_progress.is_some()
            || branch.is_some()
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
        let st = util::status_of(change);
        let tip = ui::change_tip(&doc.path, doc.orig_path.as_deref());
        let menu_doc = doc.clone();
        ui::pressable(SharedString::from(format!(
            "overview.file.{}/{}",
            doc.repo, doc.path
        )))
        .test_support()
        .role(Role::Button)
        .aria_label(path)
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
        .child(ui::status(st, cx))
        .child(ui::change_label(
            &doc.path,
            doc.orig_path.as_deref(),
            st,
            cx,
        ))
        .children(stats)
        .on_aux_click(move |e, w, cx| {
            if e.is_secondary() {
                crate::files::change_menu(menu_doc.clone(), st).show(e.position(), w, cx);
            }
        })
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
        let Some(repo) = self.shown_repo(cx) else {
            return;
        };
        let name = Workspace::get(cx).name_of(&repo).to_string();
        let all: Vec<_> = self
            .files(&repo, cx)
            .into_iter()
            .map(|(doc, c)| (doc, util::status_of(&c)))
            .collect();
        if all.is_empty() {
            return;
        }
        let idx = self
            .selected
            .as_ref()
            .and_then(|s| all.iter().position(|(d, _)| d == s))
            .unwrap_or(0);
        if ui::menu::is_trigger(e) {
            let (doc, st) = &all[idx];
            let pos = ui::menu::scroll_anchor(&self.scroll, self.header_items + idx);
            crate::files::change_menu(doc.clone(), *st).show(pos, w, cx);
            cx.stop_propagation();
            return;
        }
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
                self.reveal = true;
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let mut pending = false;
        let mut unavailable = false;
        let mut checked = 0;
        let work = Workspace::get(cx);
        let offline = !work.scope().is_connected();
        let shared = self.shared_branch(work);
        let mut groups = vec![];
        for repo in work.session_repos().iter().filter(|_| self.active) {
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
                let files = self.files(&repo.path, cx);
                if !Self::has_activity(status, &branch, &files) {
                    continue;
                }
                groups.push((repo, status, branch, files));
            }
        }
        let total: usize = groups.iter().map(|g| g.3.len()).sum();
        let shown = match &self.repo_filter {
            Some(p) => groups.iter().position(|g| g.0.path == *p),
            None => self
                .selected
                .as_ref()
                .and_then(|d| groups.iter().position(|g| g.0.path == d.repo))
                .or_else(|| (!groups.is_empty()).then_some(0)),
        };
        let active_repo = self
            .repo_filter
            .as_deref()
            .or_else(|| shown.map(|i| groups[i].0.path.as_str()));
        let picker_scope = active_repo
            .map(|p| ui::RepoScope::Pinned(p.to_owned()))
            .unwrap_or(ui::RepoScope::Follow);
        let session_len = work.session_repos().len();
        let group = shown.and_then(|i| groups.get(i));
        let meta = group.map(|(repo, _, _, files)| {
            let (added, deleted) = files
                .iter()
                .filter_map(|(doc, _)| self.line_counts(doc, cx).flatten())
                .fold((0, 0), |(a, d), (x, y)| (a + x, d + y));
            let count = format!("{} {}", files.len(), plural(files.len(), "file", "files"));
            let label = if session_len < 2 {
                format!("{} · {count}", repo.name)
            } else {
                count.clone()
            };
            div()
                .id("room.changes.meta")
                .test_support()
                .aria_label(label)
                .flex()
                .flex_none()
                .items_center()
                .gap(space::XS)
                .text_size(text::label())
                .text_color(t.muted)
                .when(session_len < 2, |d| {
                    d.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.fg)
                            .child(repo.name.clone()),
                    )
                    .child(div().flex_none().child("·"))
                })
                .child(div().flex_none().whitespace_nowrap().child(count))
                .when(added + deleted > 0, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_none()
                            .gap(space::XS)
                            .font_family(mono(cx))
                            .whitespace_nowrap()
                            .child(div().text_color(t.added).child(format!("+{added}")))
                            .child(div().text_color(t.deleted).child(format!("−{deleted}"))),
                    )
                })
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
        let keys: Vec<_> = ["diff.next", "diff.prev"]
            .map(|id| keymap::chord_for(id, cx))
            .into_iter()
            .filter(|c| !c.is_empty() && self.selected.is_some())
            .map(|c| ui::kbd(c, cx))
            .collect();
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
        } else if (total == 0 && checked > 0 && checked == session_len)
            || (self.repo_filter.is_some() && group.is_none())
        {
            Some(("overview.changeNote", "No changes"))
        } else {
            None
        };
        let notes = note.map(|(id, note)| {
            let note: SharedString = if checked > 0 && checked < session_len {
                format!("{note} · {checked}/{session_len} checked").into()
            } else {
                note.into()
            };
            div()
                .id(id)
                .test_support()
                .aria_label(note.clone())
                .text_size(text::small())
                .text_color(t.muted)
                .child(note)
        });
        let state = shown
            .zip(group)
            .and_then(|(i, (_, status, branch, _))| self.state_line(i, status, branch, cx));
        self.header_items = usize::from(notes.is_some()) + usize::from(state.is_some());
        if std::mem::take(&mut self.reveal)
            && let Some(i) = group.and_then(|g| {
                g.3.iter()
                    .position(|(d, _)| Some(d) == self.selected.as_ref())
            })
        {
            self.scroll.scroll_to_item(self.header_items + i);
        }
        let rows = group.map(|(_, _, _, files)| {
            files
                .iter()
                .map(|(doc, c)| self.file(doc.clone(), c, cx))
                .collect::<Vec<_>>()
        });
        let has_groups = !groups.is_empty();
        drop(groups);
        let entity = cx.entity();
        let picker = ui::repo_picker(
            "room.changes.repo",
            &picker_scope,
            false,
            move |next, _, cx| {
                if let ui::RepoScope::Pinned(path) = next {
                    entity.update(cx, |this, cx| {
                        this.repo_filter = Some(path);
                        this.sync(cx);
                    });
                }
            },
            window,
            cx,
        );
        let bar = div()
            .id("room.changes.repos")
            .test_support()
            .flex()
            .flex_none()
            .min_w_0()
            .items_start()
            .gap(space::SM)
            .px(space::LG)
            .py(space::SM)
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h(segment::height())
                    .flex_wrap()
                    .items_center()
                    .gap(space::SM)
                    .children(picker)
                    .children(meta),
            )
            .when(full.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::SM)
                        .children(keys)
                        .children(full),
                )
            });
        let diff = self.diff.clone().filter(|_| self.selected.is_some());
        let list = div()
            .id("room.changes.focus")
            .test_support()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .gap(space::XXS)
            .overflow_y_scroll()
            .px(space::LG)
            .py(space::SM)
            .children(notes)
            .children(state)
            .children(rows.into_iter().flatten());
        let list = if diff.is_some() {
            let (min, files) = (f32::from(room::row()), f32::from(room::DIFF_MIN) / 2.);
            let key = format!(
                "room.files.{}.{}",
                self.workspace.as_deref().unwrap_or_default(),
                self.session
            );
            ui::pane(key, ui::Edge::Bottom, files, min, 1400.)
                .named("Changes files divider")
                .flex_shrink(1.)
                .min_h(room::row())
                .child(list.size_full())
                .into_any_element()
        } else {
            list.flex_none()
                .max_h(room::DIFF_MIN / 2.)
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .when(has_groups, |d| d.child(bar))
            .child(list)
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
            .child(self.body(window, cx))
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
