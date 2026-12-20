use std::cell::RefCell;
use std::collections::HashMap;
use std::mem;
use std::rc::Rc;

use detached_core::error::Result;
use detached_core::types::{self, FileChange, Hunk, MergeRequest, MrAction, MrState, Side};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, Entity, FontWeight, Hsla, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, div, prelude::FluentBuilder, px, relative,
};

use super::merge::MergeWidget;
use super::mr::{bare_title, is_gitlab, links};
use super::thread::{DraftKey, Thread};
use super::{Pipelines, action_notice, color, glyph, labeled, labelled, name, note, now};
use crate::files::{Annotation, DiffDoc, DiffOptions, DiffSide, DiffView, Links, markdown_options};
use crate::history::CommitDetails;
use crate::util::{ago, base_name, dir_name, status_of, when};
use kernel::activity::{Activity, Level};
use kernel::calls::{ForgeEdit, ForgeRead, ForgeView, MrComparison, MrDetail, Scope};
use kernel::forge;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workspace::Workspace;
use render::Markdown;
use serde::{Deserialize, Serialize};
use ui::key_hints::HintClick;
use ui::page::{self, button};
use ui::{self, Edge, Icon, radius, text, theme, theme::control::SMALL_ICON};

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Overview,
    Commits,
    Changes,
    Pipelines,
}

const TABS: [(Tab, &str); 4] = [
    (Tab::Overview, "Overview"),
    (Tab::Commits, "Commits"),
    (Tab::Changes, "Changes"),
    (Tab::Pipelines, "Pipelines"),
];

const MOVED: &str = "The source branch moved; line comments are off until you refresh.";

/// The diff's ends and what lies between, resolved on the first visit to Commits or Changes.
enum Refs {
    Unresolved,
    Loading { _task: Task<()> },
    Failed(String),
    Ready(MrComparison),
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct PendingReview {
    project: types::Project,
    base: String,
    head: String,
    comments: Vec<types::ReviewComment>,
    #[serde(default)]
    summary: String,
    attempted: bool,
}

impl PendingReview {
    fn matches(&self, mr: &MergeRequest) -> bool {
        self.project == mr.target_project && self.base == mr.base_sha && self.head == mr.head_sha
    }
}

pub struct MrPage {
    pub(super) read_only: bool,
    repo: String,
    scope: Scope,
    detail: Interest<MrDetail>,
    _detail: Subscription,
    remote: Option<String>,
    number: u64,
    tab: Tab,
    mr: Option<MergeRequest>,
    error: Option<String>,
    /// The last action's error.
    failure: Option<String>,
    busy: bool,
    /// Close waits for its confirm.
    closing: bool,
    description: Option<Entity<Markdown>>,
    threads: Vec<Entity<Thread>>,
    comment: Entity<Thread>,
    review: Entity<TextareaState>,
    pending_review: Option<PendingReview>,
    review_key: String,
    pub(super) merge: MergeWidget,
    pipelines: Option<Entity<Pipelines>>,
    refs: Refs,
    commit: Option<(String, Entity<CommitDetails>)>,
    file: Option<FileChange>,
    /// On GitHub the PR diff's hunks of the file, which take line comments.
    hunks: Rc<RefCell<Vec<Hunk>>>,
    /// Only while Changes shows, since it takes F7 and Go to Line from the viewer.
    diff: Option<Entity<DiffView>>,
    /// The file's threads under their lines.
    zones: Vec<Entity<Thread>>,
    draft: Option<(DiffSide, u32, Entity<Thread>)>,
    pub(super) discussion_drafts: HashMap<DraftKey, String>,
    jira: crate::jira::JiraKeyCache,
    _hunks: Task<()>,
    _review: Subscription,
}

impl MrPage {
    pub(super) fn matches_remote(&self, cx: &App) -> bool {
        let remote =
            Settings::in_scope(cx, self.scope.id()).and_then(|s| s.mr_remotes.get(&self.repo));
        remote == self.remote.as_ref()
    }

    /// None until the MR loads.
    pub fn title(&self) -> Option<&str> {
        self.mr.as_ref().map(bare_title)
    }

    pub fn raise(&self, cx: &App) {
        if let Some(d) = &self.diff {
            d.read(cx).raise(cx);
        }
    }

    pub fn new(
        repo: String,
        number: u64,
        read_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let page = cx.weak_entity();
        let comment = cx.new(|cx| Thread::comment(page, window, cx));
        let scope = Workspace::get(cx).scope().clone();
        let review_key = scope
            .id()
            .ui_key("forge.review", &[&repo, &number.to_string()]);
        let pending_review: Option<PendingReview> = if read_only {
            None
        } else {
            ui_state::get(&review_key, cx)
        };
        let review = cx.new(|cx| {
            let mut text = TextareaState::new(window, cx)
                .rows(2)
                .placeholder("Review summary");
            if let Some(pending) = &pending_review {
                text.set_value(&pending.summary, window, cx);
            }
            text
        });
        let typed = cx.subscribe(&review, |_, _, _: &InputEvent, cx| cx.notify());
        let remote = Settings::in_scope(cx, scope.id())
            .and_then(|s| s.mr_remotes.get(&repo))
            .cloned();
        let detail = forge::mr(cx, scope.clone(), &repo, number);
        let subscription = cx.observe(&detail, |this, entity, cx| {
            let detail = entity.read(cx);
            if detail.value.is_none() && detail.error.is_none() && this.mr.is_some() {
                this.mr = None;
                this.refs = Refs::Unresolved;
                this.merge = MergeWidget::default();
                this.threads.clear();
                (this.file, this.diff, this.draft) = (None, None, None);
            }
            if !detail.loading() {
                let error = detail.error.clone();
                if let Some(MrDetail { mr, threads }) =
                    detail.value.clone().filter(|_| error.is_none())
                {
                    this.set(mr, threads, cx);
                } else if error.is_some() && (this.mr.is_none() || this.scope.is_connected()) {
                    this.error = error;
                    this.merge = MergeWidget::default();
                }
            }
            cx.notify();
        });
        MrPage {
            read_only,
            repo,
            scope,
            detail: Interest::new(detail, cx),
            _detail: subscription,
            remote,
            number,
            tab: Tab::Overview,
            mr: None,
            error: None,
            failure: None,
            busy: false,
            closing: false,
            description: None,
            threads: vec![],
            comment,
            review,
            pending_review,
            review_key,
            merge: MergeWidget::default(),
            pipelines: None,
            refs: Refs::Unresolved,
            commit: None,
            file: None,
            hunks: Rc::default(),
            diff: None,
            zones: vec![],
            draft: None,
            discussion_drafts: HashMap::new(),
            jira: crate::jira::JiraKeyCache::default(),
            _hunks: Task::ready(()),
            _review: typed,
        }
    }

    fn set(&mut self, m: MergeRequest, threads: Vec<types::Thread>, cx: &mut Context<Self>) {
        let changed = self.mr.as_ref().is_none_or(|old| {
            (&old.base_sha, &old.start_sha, &old.head_sha)
                != (&m.base_sha, &m.start_sha, &m.head_sha)
        });
        if changed {
            self.refs = Refs::Unresolved;
        }
        let old = mem::take(&mut self.threads);
        self.threads = views(old, threads, false, &links(&m), cx);
        self.set_mr(m, cx);
        self.error = None;
        self.annotate(cx);
        self.resolve(cx);
    }

    fn set_mr(&mut self, m: MergeRequest, cx: &mut Context<Self>) {
        if self.mr.as_ref().map(|o| &o.description) != Some(&m.description) {
            let (text, links) = (m.description.clone(), links(&m));
            self.description = (!text.trim().is_empty()).then(|| {
                let opts = markdown_options(links, true, cx);
                cx.new(|cx| Markdown::new(text, opts, cx))
            });
        }
        if m.state != MrState::Open {
            self.merge = MergeWidget::default();
        }
        self.mr = Some(m);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refs = Refs::Unresolved;
        self.detail.refresh(cx);
    }

    fn resolve(&mut self, cx: &mut Context<Self>) {
        let wanted = matches!(self.tab, Tab::Commits | Tab::Changes);
        let wanted = wanted && matches!(self.refs, Refs::Unresolved);
        let Some(m) = self.mr.clone().filter(|_| wanted) else {
            return;
        };
        let done = self
            .scope
            .mr_comparison(cx, self.repo.clone(), m, !self.read_only);
        let task = kernel::spawn_entity(cx, async move |this, cx| {
            let r = done.await;
            this.update(cx, |this, cx| this.resolved(r, cx)).ok();
        });
        self.refs = Refs::Loading { _task: task };
        cx.notify();
    }

    fn resolved(
        &mut self,
        r: Result<(MrComparison, Option<MergeRequest>)>,
        cx: &mut Context<Self>,
    ) {
        let ready = match r {
            Ok((ready, reloaded)) => {
                if let Some(m) = reloaded {
                    self.set_mr(m, cx);
                }
                ready
            }
            Err(e) => {
                let details = e.to_string();
                let summary = detached_core::git::error_summary(&details);
                Activity::global(cx).update(cx, |a, cx| {
                    a.record(
                        Level::Error,
                        format!("Could not load merge request changes: {summary}\n{details}"),
                        cx,
                    );
                });
                self.refs = Refs::Failed(summary);
                (self.file, self.draft) = (None, None);
                return self.mount_diff(cx);
            }
        };
        let file = self.file.take();
        let file = file.and_then(|f| ready.files.iter().find(|x| x.path == f.path).cloned());
        self.refs = Refs::Ready(ready);
        match file {
            Some(f) => self.pick(f, cx),
            None => {
                self.draft = None;
                self.mount_diff(cx);
            }
        }
    }

    fn select(&mut self, sha: String, cx: &mut Context<Self>) {
        let (repo, shas) = (self.repo.clone(), vec![sha.clone()]);
        let scope = self.scope.clone();
        let details = cx.new(|cx| CommitDetails::in_scope(scope, repo, shas, false, cx));
        self.commit = Some((sha, details));
        cx.notify();
    }

    /// Shows `f`'s diff; on GitHub its hunks load meanwhile.
    fn pick(&mut self, f: FileChange, cx: &mut Context<Self>) {
        let (Some(m), Refs::Ready(r)) = (&self.mr, &self.refs) else {
            return;
        };
        if self.file.as_ref() == Some(&f) && self.diff.is_some() {
            return;
        }
        self.hunks = Rc::default();
        self._hunks = Task::ready(());
        if !is_gitlab(m) {
            let doc = DiffDoc {
                repo: self.repo.clone(),
                path: f.path.clone(),
                orig_path: f.orig_path.clone(),
                left: Side::Rev {
                    rev: r.base.clone(),
                },
                right: Side::Rev {
                    rev: r.head.clone(),
                },
            };
            let ranges =
                self.scope
                    .forge_read(
                        cx,
                        self.repo.clone(),
                        ForgeRead::Hunks(doc),
                        |view| match view {
                            ForgeView::Hunks(hunks) => Some(hunks),
                            _ => None,
                        },
                    );
            let hunks = self.hunks.clone();
            self._hunks = cx.spawn(async move |_, cx| match ranges.await {
                Ok(h) => *hunks.borrow_mut() = h,
                Err(e) => cx.update(|cx| {
                    Activity::global(cx).update(cx, |a, cx| a.say(e.to_string(), true, cx))
                }),
            });
        }
        (self.file, self.draft) = (Some(f), None);
        self.mount_diff(cx);
    }

    /// Makes the diff of the picked file while Changes shows, else drops it.
    fn mount_diff(&mut self, cx: &mut Context<Self>) {
        self.diff = None;
        let (Some(m), Refs::Ready(r), Some(f), Tab::Changes) =
            (&self.mr, &self.refs, &self.file, self.tab)
        else {
            return self.annotate(cx);
        };
        let doc = DiffDoc {
            repo: self.repo.clone(),
            path: f.path.clone(),
            orig_path: f.orig_path.clone(),
            left: Side::Rev {
                rev: r.base.clone(),
            },
            right: Side::Rev {
                rev: r.head.clone(),
            },
        };
        let page = cx.weak_entity();
        let on_add = (!self.read_only && !r.moved && m.state == MrState::Open).then(|| {
            Rc::new(
                move |side, line, other, window: &mut Window, cx: &mut App| {
                    page.update(cx, |p, cx| p.add_draft(side, line, other, window, cx))
                        .ok();
                },
            ) as _
        });
        let hunks = self.hunks.clone();
        let commentable = (!is_gitlab(m))
            .then(|| Rc::new(move |side, line| in_hunks(&hunks.borrow(), side, line)) as _);
        let options = DiffOptions {
            on_add,
            commentable,
            ..DiffOptions::default()
        };
        let scope = self.scope.clone();
        self.diff = Some(cx.new(|cx| DiffView::in_scope(scope, doc, options, cx)));
        self.annotate(cx);
    }

    fn add_draft(
        &mut self,
        side: DiffSide,
        line: u32,
        other: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(m), Refs::Ready(r), Some(f)) = (&self.mr, &self.refs, &self.file) else {
            return;
        };
        let start = line_comment(
            is_gitlab(m),
            f,
            [&r.base, &r.start, &r.head],
            side,
            line,
            other,
        );
        let queueable = !is_gitlab(m)
            && self
                .pending_review
                .as_ref()
                .is_none_or(|r| !r.attempted && r.matches(m));
        let page = cx.weak_entity();
        let key = DraftKey::Line {
            path: f.path.clone(),
            head: r.head.clone(),
            original: side == DiffSide::Original,
            line,
        };
        let saved = self.discussion_drafts.get(&key).cloned();
        let view = cx.new(|cx| Thread::draft(page, start, queueable, key, saved, window, cx));
        self.draft = Some((side, line, view));
        self.annotate(cx);
    }

    pub(super) fn drop_draft(&mut self, cx: &mut Context<Self>) {
        self.draft = None;
        self.annotate(cx);
    }

    /// Hands the diff a view per thread on the file, then the draft.
    fn annotate(&mut self, cx: &mut Context<Self>) {
        let (Some(m), Some(f), Some(diff)) = (&self.mr, &self.file, self.diff.clone()) else {
            self.zones.clear();
            return cx.notify();
        };
        let links = links(m);
        let moved = matches!(&self.refs, Refs::Ready(r) if r.moved);
        let on: Vec<_> = self
            .threads
            .iter()
            .filter(|_| !moved)
            .filter_map(|v| v.read(cx).thread().filter(|t| on_file(t, f)).cloned())
            .collect();
        let at: Vec<_> = on.iter().filter_map(|t| t.position.clone()).collect();
        self.zones = views(mem::take(&mut self.zones), on, true, &links, cx);
        let mut notes: Vec<_> = (at.into_iter().zip(&self.zones))
            .map(|(p, v)| Annotation {
                side: match p.side {
                    types::DiffSide::Old => DiffSide::Original,
                    types::DiffSide::New => DiffSide::Modified,
                },
                line: p.line,
                view: v.clone().into(),
            })
            .collect();
        if !moved {
            notes.extend(self.draft.as_ref().map(|(side, line, v)| Annotation {
                side: *side,
                line: *line,
                view: v.clone().into(),
            }));
        }
        diff.update(cx, |d, cx| d.set_annotations(notes, cx));
        cx.notify();
    }

    pub(super) fn act(&mut self, a: MrAction, cx: &mut Context<Self>) -> Task<bool> {
        if self.read_only || self.busy {
            return Task::ready(false);
        }
        let Some(mr) = &self.mr else {
            return Task::ready(false);
        };
        let edit = ForgeEdit::Review {
            project: mr.target_project.clone(),
            number: self.number,
            action: a,
        };
        self.busy = true;
        cx.notify();
        let done = self.scope.edit_forge(cx, self.repo.clone(), edit);
        kernel::spawn_entity_or(
            cx,
            || false,
            async move |this, cx| {
                let r = done.await;
                let ok = r.is_ok();
                cx.update(|cx| {
                    action_notice(
                        &r,
                        "Merge request updated",
                        "Could not update merge request",
                        cx,
                    )
                });
                this.update(cx, |this, cx| {
                    (this.busy, this.failure) = (false, r.err().map(|e| e.to_string()));
                    cx.notify();
                })
                .ok();
                ok
            },
        )
    }

    pub(super) fn queue_review_comment(
        &mut self,
        action: MrAction,
        cx: &mut Context<Self>,
    ) -> bool {
        let MrAction::LineComment {
            body,
            path,
            old_line,
            new_line,
            head_sha,
            ..
        } = action
        else {
            return false;
        };
        let Some(mr) = self
            .mr
            .as_ref()
            .filter(|mr| !is_gitlab(mr) && mr.state == MrState::Open && mr.head_sha == head_sha)
        else {
            return false;
        };
        let (side, line) = match (old_line, new_line) {
            (_, Some(line)) => (types::DiffSide::New, line),
            (Some(line), None) => (types::DiffSide::Old, line),
            _ => return false,
        };
        self.pending_review = ui_state::get(&self.review_key, cx);
        let pending = self.pending_review.get_or_insert_with(|| PendingReview {
            project: mr.target_project.clone(),
            base: mr.base_sha.clone(),
            head: head_sha,
            comments: Vec::new(),
            summary: String::new(),
            attempted: false,
        });
        if pending.attempted || !pending.matches(mr) {
            return false;
        }
        pending.comments.push(types::ReviewComment {
            body,
            path,
            side,
            line,
        });
        ui_state::set(&self.review_key, pending, cx);
        cx.notify();
        true
    }

    fn submit_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mr) = self.mr.as_ref().filter(|m| m.state == MrState::Open) else {
            return;
        };
        self.pending_review = ui_state::get(&self.review_key, cx);
        let Some(pending) = &mut self.pending_review else {
            return;
        };
        let body = self.review.read(cx).value().trim().to_string();
        if self.busy || pending.attempted || !pending.matches(mr) || body.is_empty() {
            return;
        }
        let action = MrAction::ReviewComments {
            base_sha: pending.base.clone(),
            head_sha: pending.head.clone(),
            body: body.clone(),
            comments: pending.comments.clone(),
        };
        pending.attempted = true;
        pending.summary = body;
        let saved = pending.clone();
        let key = self.review_key.clone();
        ui_state::set(&key, &saved, cx);
        let done = self.act(action, cx);
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            if done.await {
                cx.update(|_, cx| {
                    if ui_state::get::<PendingReview>(&key, cx).as_ref() == Some(&saved) {
                        ui_state::set(&key, None::<PendingReview>, cx);
                    }
                })
                .ok();
                this.update_in(cx, |this, window, cx| {
                    this.pending_review = ui_state::get(&this.review_key, cx);
                    this.review.update(cx, |s, cx| s.set_value("", window, cx));
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn request_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.review.read(cx).value().trim().to_string();
        let done = self.act(MrAction::RequestChanges { body }, cx);
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            if done.await {
                this.update_in(cx, |this, window, cx| {
                    this.review.update(cx, |s, cx| s.set_value("", window, cx))
                })
                .ok();
            }
        })
        .detach();
    }

    fn set_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if tab == self.tab {
            return;
        }
        if self.tab == Tab::Overview {
            self.merge = MergeWidget::default();
        }
        let (repo, n) = (
            Some((self.scope.clone(), self.repo.clone())),
            Some(self.number),
        );
        self.tab = tab;
        self.pipelines = (tab == Tab::Pipelines)
            .then(|| cx.new(|cx| Pipelines::new(repo, n, self.read_only, window, cx)));
        self.mount_diff(cx);
        self.resolve(cx);
    }

    /// Two rows on every tab: the MR, its state and pipeline, the tabs; then who wants what.
    fn header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let scope = self.scope.clone();
        let chip_id = SharedString::from(format!("mr.page.jira.{}.{}", self.repo, self.number));
        let jira_chip = self
            .mr
            .clone()
            .and_then(|m| {
                self.jira
                    .key_for(&scope, [m.source_branch.as_str(), m.title.as_str()], cx)
            })
            .map(|(key, chip)| crate::jira::issue_chip(chip_id, &key, &chip, scope, window, cx));
        let t = theme(cx);
        let m = self.mr.as_ref();
        let sign = if m.is_some_and(is_gitlab) { '!' } else { '#' };
        let page = cx.weak_entity();
        let pick = move |tab, window: &mut Window, cx: &mut App| {
            page.update(cx, |p, cx| p.set_tab(tab, window, cx)).ok();
        };
        let left = div()
            .flex()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap(ui::space::MD)
            .child(
                labeled("mr.number", format!("{sign}{}", self.number))
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .when_some(m, |d, m| {
                let (title, tip) = (bare_title(m).to_string(), m.title.clone());
                let (state, shown, ink) = match m.state {
                    MrState::Open => ("open", "Open", t.success),
                    MrState::Merged => ("merged", "Merged", t.accent),
                    MrState::Closed => ("closed", "Closed", t.muted),
                };
                d.child(
                    labeled("mr.title", title)
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
                )
                .when(m.draft, |d| {
                    d.child(pill("mr.draft_pill", "Draft", "Draft", t.muted, t.line))
                })
                .child(pill("mr.state", state, shown, ink, ink.opacity(0.5)))
                .children(jira_chip)
                .when_some(m.pipeline.clone(), |d, s| {
                    let page = cx.weak_entity();
                    d.child(
                        ui::pressable("mr.pipeline")
                            .test_support()
                            .aria_label(format!("Pipeline {}", name(&s)))
                            .gap(ui::space::XS)
                            .h(theme::scale(px(24.)))
                            .px(ui::space::SM)
                            .rounded(radius::ICON_BUTTON)
                            .text_size(text::small())
                            .hover(|d| d.bg(t.hover))
                            .tooltip(|window, cx| Tooltip::new("Pipelines").build(window, cx))
                            .on_hint_click(move |_, window, cx| {
                                page.update(cx, |p, cx| p.set_tab(Tab::Pipelines, window, cx))
                                    .ok();
                            })
                            .child(div().text_color(color(&s, cx)).child(glyph(&s)))
                            .child(name(&s)),
                    )
                })
            });
        let top = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(ui::space::MD)
            .min_w_0()
            .text_size(text::title())
            .child(left)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .flex_none()
                    .items_center()
                    .gap(ui::space::MD)
                    .child(ui::segmented("mr.tabs", &TABS, self.tab, pick, cx))
                    .child(
                        ui::icon_button("mr.refresh", Icon::Refresh, cx)
                            .test_support()
                            .tooltip(|window, cx| Tooltip::new("Refresh").build(window, cx))
                            .on_hint_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            );
        ui::band(div(), cx)
            .id("mr.header")
            .test_support()
            .flex()
            .flex_col()
            .flex_none()
            .justify_center()
            .gap(ui::space::XXS)
            .min_h(theme::forge::bar())
            .pl(ui::space::XL)
            .pr(ui::space::MD)
            .py(ui::space::SM)
            .min_w_0()
            .whitespace_nowrap()
            .child(top)
            .child(match m {
                Some(m) => self.meta(m, cx).into_any_element(),
                None => div().h(theme::forge::meta_row()).into_any_element(),
            })
    }

    fn meta(&self, m: &MergeRequest, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let source = match m.source_project.path.as_str() {
            p if p == m.target_project.path => m.source_branch.clone(),
            "" => format!("a deleted fork:{}", m.source_branch),
            p => format!("{p}:{}", m.source_branch),
        };
        let updated = (m.updated > 0).then(|| {
            (
                ago(m.updated, now()),
                format!("Updated {}", when(m.updated)),
            )
        });
        let said = match &updated {
            Some((u, _)) => format!("{} · {source} → {} · {u}", m.author, m.target_branch),
            None => format!("{} · {source} → {}", m.author, m.target_branch),
        };
        let branch = |id: &'static str, b: String| {
            let tip = b.clone();
            div()
                .id(id)
                .min_w_0()
                .truncate()
                .px(ui::space::SM)
                .rounded(radius::KBD)
                .bg(t.selected_inactive)
                .font_family(theme::mono(cx))
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .child(b)
        };
        let author = m.author.clone();
        let author_tip = author.clone();
        let url = m.web_url.clone();
        labelled("mr.meta", said)
            .flex()
            .items_center()
            .gap(ui::space::SM)
            .h(theme::forge::meta_row())
            .min_w_0()
            .overflow_hidden()
            .text_size(text::small())
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .items_center()
                    .gap(ui::space::XS)
                    .child(
                        div()
                            .id("mr.author")
                            .min_w_0()
                            .max_w(theme::forge::author_max())
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .tooltip(move |w, cx| Tooltip::new(author_tip.clone()).build(w, cx))
                            .child(author),
                    )
                    .child(div().flex_none().text_color(t.muted).child("·"))
                    .child(branch("mr.source", source))
                    .child(div().flex_none().text_color(t.muted).child("→"))
                    .child(branch("mr.target", m.target_branch.clone()))
                    .when_some(updated, |d, (updated, updated_tip)| {
                        d.child(div().flex_none().text_color(t.muted).child("·"))
                            .child(
                                div()
                                    .id("mr.updated")
                                    .flex_none()
                                    .text_color(t.muted)
                                    .tooltip(move |w, cx| {
                                        Tooltip::new(updated_tip.clone()).build(w, cx)
                                    })
                                    .child(updated),
                            )
                    }),
            )
            .child(
                ui::titled(
                    ui::icon_button(
                        "mr.open",
                        Icon::External.size(theme::control::SMALL_ICON),
                        cx,
                    ),
                    "Open in browser",
                )
                .h(theme::forge::meta_row())
                .min_w(theme::forge::meta_row())
                .test_support()
                .on_hint_click(move |_, _, cx| cx.open_url(&url)),
            )
    }

    /// Labels, Reviewers and Approved by, each when there are some.
    fn facts(&self, m: &MergeRequest, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = theme(cx);
        let pill = |(i, l): (usize, &String)| {
            let tip = l.clone();
            div()
                .id(("mr.label", i))
                .max_w(theme::control::tag_max())
                .min_w_0()
                .truncate()
                .px(ui::space::SM)
                .rounded(radius::PILL)
                .bg(t.hover)
                .text_size(text::label())
                .font_weight(FontWeight::SEMIBOLD)
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .child(l.clone())
        };
        let facts = [
            ("mr.labels", "Labels", &m.labels, true),
            ("mr.reviewers", "Reviewers", &m.reviewers, false),
            ("mr.approved", "Approved by", &m.approved_by, false),
        ];
        let facts = facts.into_iter().filter(|f| !f.2.is_empty());
        let fact = |(id, dt, all, pills): (&'static str, &'static str, &Vec<String>, bool)| {
            let dd = match pills {
                true => div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap(ui::space::XS)
                    .children(all.iter().enumerate().map(pill)),
                false => div().flex_1().min_w_0().child(all.join(", ")),
            };
            labelled(id, format!("{dt} {}", all.join(", ")))
                .flex()
                .min_w_0()
                .gap(ui::space::LG)
                .text_size(text::small())
                .child(
                    div()
                        .flex_none()
                        .w(theme::forge::fact_label())
                        .text_color(t.muted)
                        .child(dt),
                )
                .child(dd)
                .into_any_element()
        };
        facts.map(fact).collect()
    }

    fn overview(&self, m: &MergeRequest, cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let (busy, gitlab) = (self.busy, is_gitlab(m));
        let act = |a: MrAction| {
            move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                this.act(a.clone(), cx).detach()
            }
        };
        let row = || div().flex().flex_wrap().justify_start().gap(ui::space::MD);
        let open = m.state == MrState::Open;
        let blank = self.review.read(cx).value().trim().is_empty();
        let has_review = !gitlab && !self.read_only && (open || self.pending_review.is_some());
        let review_body = has_review.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(ui::space::MD)
                .child(
                    div()
                        .id("mr.review")
                        .test_support()
                        .child(Textarea::new(&self.review).disabled(!open)),
                )
                .when_some(self.pending_review.as_ref(), |d, pending| {
                    let stale = !pending.matches(m);
                    let count = pending.comments.len();
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(ui::space::SM)
                            .child(format!("Inline comments in this review ({count})"))
                            .children(pending.comments.iter().map(|c| {
                                muted(format!("{}:{} · {}", c.path, c.line, c.body), cx)
                            }))
                            .when(pending.attempted && !busy, |d| {
                                d.child("Check the pull request for the submitted review before starting a new one.")
                            })
                            .when(stale, |d| {
                                d.child("These comments are on an earlier revision.")
                            }),
                    )
                })
        });
        let action_row = row()
            .when(open, |d| d.children(self.merge.submit(m, busy, cx)))
            .when(open && gitlab, |d| {
                let (label, a) = match m.approved {
                    true => ("Unapprove", MrAction::Unapprove),
                    false => (
                        "Approve",
                        MrAction::Approve {
                            head_sha: m.head_sha.clone(),
                        },
                    ),
                };
                d.child(button("mr.approve", label, !busy, cx, act(a)))
                    .child(button(
                        "mr.request_changes",
                        "Request changes",
                        !busy,
                        cx,
                        act(MrAction::RequestChanges {
                            body: String::new(),
                        }),
                    ))
            })
            .when(has_review && open, |d| {
                d.when(!m.approved, |d| {
                    d.child(button(
                        "mr.approve",
                        "Approve",
                        !busy,
                        cx,
                        act(MrAction::Approve {
                            head_sha: m.head_sha.clone(),
                        }),
                    ))
                })
                .child(button(
                    "mr.request_changes",
                    "Request changes",
                    !busy && !blank,
                    cx,
                    |this, window, cx| this.request_changes(window, cx),
                ))
            })
            .when(has_review, |d| {
                d.when_some(self.pending_review.as_ref(), |d, pending| {
                    let stale = !pending.matches(m);
                    d.child(button(
                        "mr.review.discard",
                        "Discard review",
                        !busy,
                        cx,
                        |this, window, cx| {
                            if ui_state::get::<PendingReview>(&this.review_key, cx)
                                == this.pending_review
                            {
                                ui_state::set(&this.review_key, None::<PendingReview>, cx);
                                this.review.update(cx, |s, cx| s.set_value("", window, cx));
                            }
                            this.pending_review = ui_state::get(&this.review_key, cx);
                            cx.notify();
                        },
                    ))
                    .child(button(
                        "mr.review.submit",
                        "Submit review",
                        open && !busy && !blank && !stale && !pending.attempted,
                        cx,
                        |this, window, cx| this.submit_review(window, cx),
                    ))
                })
            })
            .when(open, |d| {
                d.child(button(
                    "mr.set_draft",
                    if m.draft {
                        "Mark as ready"
                    } else {
                        "Mark as draft"
                    },
                    !busy,
                    cx,
                    act(MrAction::SetDraft { draft: !m.draft }),
                ))
                .map(|d| match self.closing {
                    false => d.child(button("mr.close", "Close", !busy, cx, |this, _, cx| {
                        this.closing = true;
                        cx.notify();
                    })),
                    true => d
                        .child(button(
                            "mr.close.cancel",
                            "Cancel",
                            true,
                            cx,
                            |this, _, cx| {
                                this.closing = false;
                                cx.notify();
                            },
                        ))
                        .child(ui::page::danger(
                            "mr.close.confirm",
                            "Close MR",
                            cx,
                            |this, _, cx| {
                                this.closing = false;
                                this.act(MrAction::Close, cx).detach()
                            },
                        )),
                })
            })
            .when(m.state == MrState::Closed, |d| {
                d.child(button(
                    "mr.reopen",
                    "Reopen",
                    !busy,
                    cx,
                    act(MrAction::Reopen),
                ))
            });
        let threads = self.threads.iter().enumerate();
        let threads: Vec<_> = threads
            .map(|(i, v)| div().id(("thread", i)).child(v.clone()).into_any_element())
            .collect();
        let body = div()
            .flex()
            .flex_col()
            .gap(ui::space::LG)
            .max_w(px(960.))
            .px(ui::space::XL)
            .pt(ui::space::XL)
            .pb(ui::space::XXL)
            .children(self.facts(m, cx))
            .when_some(self.description.clone(), |d, md| {
                d.child(
                    labelled("mr.description", m.description.clone())
                        .px(ui::space::LG)
                        .py(ui::space::LG)
                        .border_1()
                        .border_color(t.line)
                        .rounded(radius::FIELD)
                        .child(md),
                )
            })
            .when(open && !self.read_only, |d| {
                d.child(self.merge.render(m, busy, cx))
            })
            .children(review_body)
            .when(!threads.is_empty(), |d| {
                d.child(
                    div()
                        .id("mr.activity")
                        .test_support()
                        .mt(ui::space::SM)
                        .text_size(text::label())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child("ACTIVITY"),
                )
                .children(threads)
            })
            .when(!self.read_only, |d| {
                d.child(div().id("mr.comment").child(self.comment.clone()))
            });
        let has_footer = !self.read_only && (open || m.state == MrState::Closed || has_review);
        let footer = has_footer.then(|| {
            div()
                .id("mr.bar")
                .test_support()
                .flex()
                .flex_col()
                .gap(ui::space::SM)
                .max_w(px(960.))
                .px(ui::space::XL)
                .py(ui::space::MD)
                .child(action_row)
                .into_any_element()
        });
        div()
            .id("mr.overview")
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .child(ui::pinned(body, footer, cx))
    }

    fn commits(&self, r: &MrComparison, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let rows = r.commits.iter().enumerate().map(|(i, c)| {
            let on = self.commit.as_ref().is_some_and(|x| x.0 == c.sha);
            let (sha, at) = (c.sha.clone(), when(c.time));
            let short = c.sha.get(..8).unwrap_or(&c.sha).to_string();
            ui::row(("commit", i), on, cx)
                .test_support()
                .aria_label(format!("{short} {}", c.subject))
                .aria_selected(on)
                .h(ui::theme::control::height())
                .mx(ui::space::SM)
                .whitespace_nowrap()
                .on_hint_click(cx.listener(move |this, _, _, cx| this.select(sha.clone(), cx)))
                .child(muted(short, cx).font_family(theme::mono(cx)))
                .child(div().flex_1().min_w_0().truncate().child(c.subject.clone()))
                .child(muted(c.author.clone(), cx).max_w(px(100.)).truncate())
                .child(
                    muted(ago(c.time, now()), cx)
                        .id("ago")
                        .tooltip(move |window, cx| Tooltip::new(at.clone()).build(window, cx)),
                )
        });
        let rows: Vec<_> = rows.collect();
        let list = match rows.is_empty() {
            true => note("mr.no_commits", "No commits", t.muted),
            false => div()
                .id("mr.commits")
                .flex_1()
                .min_w_0()
                .py(ui::space::SM)
                .overflow_y_scroll()
                .children(rows)
                .into_any_element(),
        };
        let side = match &self.commit {
            Some((_, details)) => details.clone().into_any_element(),
            None => note("mr.no_commit", "Select a commit", t.muted),
        };
        div().flex().size_full().child(list).child(
            ui::pane("mr.side", Edge::Left, 420., 260., 1000.)
                .named("Merge request details divider")
                .flex()
                .flex_col()
                .border_l_1()
                .border_color(t.line)
                .child(side),
        )
    }

    fn changes(&self, r: &MrComparison, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let count = |f: &FileChange| {
            if r.moved {
                return 0;
            }
            let on = |v: &Entity<Thread>| v.read(cx).thread().is_some_and(|t| on_file(t, f));
            self.threads.iter().filter(|v| on(v)).count()
        };
        let rows: Vec<_> = r
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let on = self.file.as_ref().is_some_and(|x| x.path == f.path);
                let tip = match &f.orig_path {
                    Some(o) => format!("{o} → {}", f.path),
                    None => f.path.clone(),
                };
                let n = count(f);
                let picked = f.clone();
                ui::row(("file", i), on, cx)
                    .test_support()
                    .aria_label(f.path.clone())
                    .aria_selected(on)
                    .h(ui::theme::control::height())
                    .mx(ui::space::SM)
                    .whitespace_nowrap()
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_hint_click(cx.listener(move |this, _, _, cx| this.pick(picked.clone(), cx)))
                    .child(ui::status(status_of(f), cx))
                    .child(
                        div()
                            .min_w_0()
                            .max_w(relative(0.7))
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(base_name(&f.path).to_string()),
                    )
                    .child(
                        muted(dir_name(&f.path).to_string(), cx)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .when(n > 0, |d| {
                        let tip = format!("{n} comment threads");
                        d.child(
                            labelled("count", n.to_string())
                                .flex()
                                .flex_none()
                                .justify_center()
                                .min_w(px(18.))
                                .px(ui::space::SM)
                                .rounded(radius::PILL)
                                .bg(t.selected)
                                .text_color(t.accent)
                                .text_size(text::label())
                                .font_weight(FontWeight::SEMIBOLD)
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tip.clone()).build(window, cx)
                                })
                                .child(n.to_string()),
                        )
                    })
            })
            .collect();
        let n = r.files.len();
        let head = format!("{n} {}", if n == 1 { "file" } else { "files" });
        let files = div()
            .id("mr.files")
            .size_full()
            .pb(ui::space::SM)
            .overflow_y_scroll()
            .child(
                labelled("mr.files_head", head.clone())
                    .px(ui::space::XL)
                    .pt(ui::space::MD)
                    .pb(ui::space::SM)
                    .text_size(text::label())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.muted)
                    .child(head.to_uppercase()),
            )
            .when_some(self.pending_review.as_ref(), |d, pending| {
                d.child(
                    div().px(ui::space::SM).child(
                        ui::button(
                            "mr.review.open",
                            format!("Review ({})", pending.comments.len()),
                            cx,
                        )
                        .test_support()
                        .on_hint_click(cx.listener(
                            |this, _, window, cx| {
                                this.set_tab(Tab::Overview, window, cx);
                            },
                        )),
                    ),
                )
            })
            .children(rows);
        let diff = match &self.diff {
            Some(d) => d.clone().into_any_element(),
            None => note("mr.no_file", "Select a file", t.muted),
        };
        div()
            .flex()
            .size_full()
            .child(
                ui::pane("mr.files", Edge::Right, 280., 180., 700.)
                    .named("Merge request files divider")
                    .border_r_1()
                    .border_color(t.line)
                    .child(files),
            )
            .child(div().id("mr.diff").flex_1().min_w_0().h_full().child(diff))
    }
}

impl Render for MrPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let body = match (&self.error, &self.mr, self.tab, &self.refs) {
            (Some(e), ..) => note("mr.error", e.clone(), t.error),
            (_, None, ..) => note("mr.loading", "Loading…", t.muted),
            (_, Some(m), Tab::Overview, _) => self.overview(m, cx).into_any_element(),
            (_, Some(_), Tab::Pipelines, _) => div()
                .size_full()
                .children(self.pipelines.clone())
                .into_any_element(),
            (.., Refs::Failed(e)) => note("mr.refs", e.clone(), t.error),
            (_, _, Tab::Commits, Refs::Ready(r)) => self.commits(r, cx).into_any_element(),
            (.., Refs::Ready(r)) => self.changes(r, cx).into_any_element(),
            _ => note("mr.refs", "Loading…", t.muted),
        };
        let moved = matches!(&self.refs, Refs::Ready(r) if r.moved) && self.tab != Tab::Overview;
        let moved = moved.then(|| {
            labelled("mr.moved", MOVED)
                .flex()
                .flex_none()
                .items_center()
                .gap(ui::space::MD)
                .px(ui::space::XL)
                .py(ui::space::SM)
                .border_b_1()
                .border_color(t.line)
                .bg(t.warning.opacity(0.12))
                .child(MOVED)
                .child(
                    ui::button("mr.moved_refresh", "Refresh", cx)
                        .on_hint_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                )
        });
        let failure = self.failure.clone().map(|f| {
            let tip = f.clone();
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .gap(ui::space::MD)
                .px(ui::space::XL)
                .py(ui::space::SM)
                .border_b_1()
                .border_color(t.line)
                .bg(t.error.opacity(0.1))
                .text_color(t.error)
                .child(
                    labeled("mr.failure", f)
                        .min_w_0()
                        .truncate()
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
                )
                .child(
                    ui::icon_button("mr.dismiss", Icon::Close.size(SMALL_ICON), cx)
                        .test_support()
                        .tooltip(|window, cx| Tooltip::new("Dismiss").build(window, cx))
                        .on_hint_click(cx.listener(|this, _, _, cx| {
                            this.failure = None;
                            cx.notify();
                        })),
                )
        });
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.header(window, cx))
            .children(failure)
            .children(moved)
            .child(div().flex_1().min_h_0().overflow_hidden().child(body))
    }
}

fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    page::muted(text, cx).flex_none().text_size(text::small())
}

/// Views of `threads`, each kept from `old` when it shows the same thread, so an open reply
/// survives a reload.
fn views(
    mut old: Vec<Entity<Thread>>,
    threads: Vec<types::Thread>,
    zone: bool,
    links: &Links,
    cx: &mut Context<MrPage>,
) -> Vec<Entity<Thread>> {
    let page = cx.weak_entity();
    let mut view = |t: types::Thread| {
        let same = old
            .iter()
            .position(|v| v.read(cx).thread().map(|x| &x.id) == Some(&t.id));
        match same {
            Some(i) => {
                let v = old.swap_remove(i);
                v.update(cx, |v, cx| v.set(t, links, cx));
                v
            }
            None => cx.new(|cx| Thread::new(page.clone(), t, zone, links, cx)),
        }
    };
    threads.into_iter().map(&mut view).collect()
}

/// Commits and files between the MR's base and head, fetching them when they are not local, and
/// the MR again when the fetched head is not the one it had.
/// A thread still on `f`, under its new or old name.
fn on_file(t: &types::Thread, f: &FileChange) -> bool {
    let at = |p: &String| *p == f.path || f.orig_path.as_ref() == Some(p);
    t.position
        .as_ref()
        .is_some_and(|p| !p.outdated && at(&p.path))
}

/// GitHub takes line comments only inside the PR diff's hunks.
fn in_hunks(hunks: &[Hunk], side: DiffSide, line: u32) -> bool {
    hunks.iter().any(|h| {
        let (start, n) = match side {
            DiffSide::Original => (h.old_start, h.old_lines),
            DiffSide::Modified => (h.new_start, h.new_lines),
        };
        (start..start + n).contains(&line)
    })
}

/// What a draft's text becomes: GitLab names both lines of an unchanged line, GitHub only the
/// clicked side.
fn line_comment(
    gitlab: bool,
    f: &FileChange,
    revision: [&str; 3],
    side: DiffSide,
    line: u32,
    other: Option<u32>,
) -> impl Fn(String) -> MrAction + 'static {
    let other = other.filter(|_| gitlab);
    let (old_line, new_line) = match side {
        DiffSide::Original => (Some(line), other),
        DiffSide::Modified => (other, Some(line)),
    };
    let path = f.path.clone();
    let old_path = f.orig_path.clone().unwrap_or_else(|| path.clone());
    let [base, start, head] = revision.map(str::to_owned);
    move |body| MrAction::LineComment {
        body,
        path: path.clone(),
        old_path: old_path.clone(),
        old_line,
        new_line,
        base_sha: base.clone(),
        start_sha: start.clone(),
        head_sha: head.clone(),
    }
}

/// The Draft and state pills, labelled `label`.
/// A state in `color`, outlined in `edge`.
fn pill(
    id: &'static str,
    label: &'static str,
    shown: &'static str,
    color: Hsla,
    edge: Hsla,
) -> impl IntoElement {
    labelled(id, label)
        .flex_none()
        .px(ui::space::MD)
        .border_1()
        .border_color(edge)
        .rounded(radius::PILL)
        .text_size(text::label())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color)
        .child(shown)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use detached_core::api;
    use detached_core::git::testutil::Sandbox;

    use super::*;

    fn change(path: &str, orig_path: Option<&str>) -> FileChange {
        FileChange {
            path: path.into(),
            orig_path: orig_path.map(Into::into),
            index: if orig_path.is_some() { 'R' } else { 'M' },
            worktree: '.',
            conflicted: false,
        }
    }

    /// `line 1` to `line <n>`, line `at` reading `text`.
    fn lines(n: u32, at: u32, text: &str) -> String {
        let line = |i| match i == at {
            true => format!("{text}\n"),
            false => format!("line {i}\n"),
        };
        (1..=n).map(line).collect()
    }

    #[test]
    fn github_takes_line_comments_inside_the_pr_hunks_only() {
        // The forge fixture: README line 3 changed, src/old.ts renamed to src/new.ts with line 10 changed.
        let sb = Sandbox::new();
        let repo = sb.path("app");
        fs::create_dir_all(repo.join("src")).unwrap();
        sb.git(&repo, &["init", "-q"]);
        fs::write(repo.join("src/old.ts"), lines(10, 0, "")).unwrap();
        sb.git(&repo, &["add", "src"]);
        let base = sb.commit(&repo, "README.md", &lines(30, 0, ""), "initial");
        sb.git(&repo, &["mv", "src/old.ts", "src/new.ts"]);
        fs::write(repo.join("src/new.ts"), lines(10, 10, "line 10 changed")).unwrap();
        sb.git(&repo, &["add", "src"]);
        let readme = lines(30, 3, "line 3 changed");
        let head = sb.commit(&repo, "README.md", &readme, "feature work");
        let r = repo.display().to_string();
        let hunks = |path, orig| api::hunk_ranges(&sb.state, &r, &base, &head, path, orig).unwrap();
        let (left, right) = (DiffSide::Original, DiffSide::Modified);

        let readme = hunks("README.md", None);
        let got = [20, 6, 7].map(|l| in_hunks(&readme, right, l));
        assert_eq!(got, [false, true, false]);
        let renamed = hunks("src/new.ts", Some("src/old.ts"));
        let got = [(right, 2), (left, 2), (left, 8), (right, 9)];
        assert_eq!(
            got.map(|(s, l)| in_hunks(&renamed, s, l)),
            [false, false, true, true]
        );
    }

    #[test]
    fn a_draft_names_both_lines_of_an_unchanged_line_on_gitlab_only() {
        let (readme, renamed) = (
            change("README.md", None),
            change("src/new.ts", Some("src/old.ts")),
        );
        let sent = |gitlab, f, side, line, other| {
            line_comment(gitlab, f, ["base", "start", "head"], side, line, other)("Hi".into())
        };
        let lc = |path: &str, old_path: &str, old_line, new_line| MrAction::LineComment {
            body: "Hi".into(),
            path: path.into(),
            old_path: old_path.into(),
            old_line,
            new_line,
            base_sha: "base".into(),
            start_sha: "start".into(),
            head_sha: "head".into(),
        };
        let (left, right) = (DiffSide::Original, DiffSide::Modified);
        let changed = sent(true, &readme, right, 3, None);
        assert_eq!(changed, lc("README.md", "README.md", None, Some(3)));
        let unchanged = sent(true, &readme, left, 5, Some(5));
        assert_eq!(unchanged, lc("README.md", "README.md", Some(5), Some(5)));
        let right_9 = sent(false, &renamed, right, 9, Some(9));
        assert_eq!(right_9, lc("src/new.ts", "src/old.ts", None, Some(9)));
        let left_8 = sent(false, &renamed, left, 8, Some(8));
        assert_eq!(left_8, lc("src/new.ts", "src/old.ts", Some(8), None));
    }

    #[test]
    fn a_thread_counts_on_its_file_by_either_name_unless_outdated() {
        let thread = |path: &str, outdated| types::Thread {
            id: "1".into(),
            resolvable: false,
            resolved: false,
            replyable: false,
            reply_to: String::new(),
            position: Some(types::Position {
                path: path.into(),
                side: types::DiffSide::New,
                line: 1,
                outdated,
            }),
            notes: vec![],
        };
        let renamed = change("src/new.ts", Some("src/old.ts"));
        let on = [
            thread("src/new.ts", false),
            thread("src/old.ts", false),
            thread("src/new.ts", true),
            thread("README.md", false),
        ];
        assert_eq!(
            on.map(|t| on_file(&t, &renamed)),
            [true, true, false, false]
        );
    }
}
