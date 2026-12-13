use std::collections::{HashMap, HashSet};

use detached_core::types::{MergeRequest, MrFilter, MrState, PipelineStatus};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{IndexPath, Sizable};
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, FontWeight, Hsla, InteractiveElement,
    IntoElement, ParentElement, Render, Role, StatefulInteractiveElement, Styled, Subscription,
    Window, div, prelude::FluentBuilder, relative, transparent_black,
};

use super::mr::{bare_title, location, number};
use super::{color, glyph, name, note, now, setup_note};
use crate::ui::key_hints::HintClick;
use crate::ui::{self, Icon, radius, text, theme};
use crate::util::{ago, fuzzy};
use kernel::calls::ScopeId;
use kernel::doc::Doc;
use kernel::forge::{self, Listed};
use kernel::nav;
use kernel::resource::Interest;
use kernel::workspace::Workspace;

const FILTERS: [(MrFilter, &str); 5] = [
    (MrFilter::Open, "Open"),
    (MrFilter::Mine, "Mine"),
    (MrFilter::ReviewRequested, "Review requested"),
    (MrFilter::Assigned, "Assigned to me"),
    (MrFilter::All, "All states"),
];

fn pipeline_explanation(status: Option<&PipelineStatus>) -> &'static str {
    match status {
        Some(PipelineStatus::Pending) => "The CI pipeline is waiting to start.",
        Some(PipelineStatus::Running) => "The CI pipeline is running.",
        Some(PipelineStatus::Success) => "The CI pipeline passed.",
        Some(PipelineStatus::Failed) => "The CI pipeline failed.",
        Some(PipelineStatus::Canceled) => "The CI pipeline was canceled.",
        Some(PipelineStatus::Skipped) => "The CI pipeline was skipped.",
        Some(PipelineStatus::Manual) => "The CI pipeline needs manual action.",
        None => "No CI pipeline is reported for this merge request.",
    }
}

/// The current repo's MRs. Search and filter belong to the view, so they reset when it remounts.
pub struct MrList {
    scope: ScopeId,
    repo: Option<String>,
    filter: usize,
    query: Entity<InputState>,
    pick: Entity<SelectState<SearchableVec<&'static str>>>,
    mrs: Option<Interest<Listed>>,
    row_focus: HashMap<u64, (FocusHandle, Subscription, Subscription)>,
    _subscriptions: Vec<Subscription>,
}

impl MrList {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query =
            cx.new(|cx| InputState::new(window, cx).placeholder("Number, title, author or branch"));
        let labels = SearchableVec::new(FILTERS.map(|f| f.1).to_vec());
        let pick = cx.new(|cx| SelectState::new(labels, Some(IndexPath::new(0)), window, cx));
        let subscriptions = vec![
            cx.observe(&Workspace::global(cx), |this, _, cx| {
                this.sync(cx);
                cx.notify();
            }),
            cx.subscribe(&query, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&pick, |this, _, e: &SelectEvent<_>, cx| {
                if let SelectEvent::Confirm(Some(label)) = e {
                    this.filter = FILTERS.iter().position(|f| f.1 == *label).unwrap_or(0);
                    this.watch(cx);
                    cx.notify();
                }
            }),
        ];
        let mut this = MrList {
            scope: Workspace::get(cx).scope().id().clone(),
            repo: None,
            filter: 0,
            query,
            pick,
            mrs: None,
            row_focus: HashMap::new(),
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().clone();
        let repo = Workspace::get(cx).current().map(String::from);
        if scope.id() != &self.scope || repo != self.repo {
            self.scope = scope.id().clone();
            self.repo = repo;
            self.row_focus.clear();
            self.watch(cx);
        }
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        self.mrs = self.repo.clone().map(|repo| {
            let scope = Workspace::get(cx).scope().clone();
            let mrs = forge::mrs(cx, scope, &repo, FILTERS[self.filter].0.clone());
            Interest::view(mrs, cx)
        });
    }

    fn header(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        ui::band(div(), cx)
            .flex()
            .flex_none()
            .items_center()
            .gap(ui::space::XS)
            .h(theme::forge::bar())
            .pl(ui::space::XL)
            .pr(ui::space::MD)
            .child(
                div()
                    .flex_1()
                    .text_size(text::title())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Merge Requests"),
            )
            .child(
                ui::icon_button("mrs.refresh", Icon::Refresh, cx)
                    .test_support()
                    .tooltip(|window, cx| Tooltip::new("Refresh").build(window, cx))
                    .on_hint_click(cx.listener(|this, _, _, cx| {
                        if let Some(mrs) = &this.mrs {
                            mrs.refresh(cx);
                        }
                    })),
            )
    }

    fn row(
        &self,
        m: &MergeRequest,
        shown: bool,
        focus: &FocusHandle,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let (num, title) = (number(m), bare_title(m).to_string());
        let state = match m.state {
            MrState::Open => None,
            MrState::Merged => Some(("Merged", t.accent, t.accent.opacity(0.5))),
            MrState::Closed => Some(("Closed", t.muted, t.muted.opacity(0.5))),
        };
        let branch = format!("{} → {}", m.source_branch, m.target_branch);
        let approvals = (!m.approved_by.is_empty()).then(|| format!("✓{}", m.approved_by.len()));
        let when = ago(m.updated, now());
        let draft = m.draft.then_some("Draft");
        let opt = |s: Option<&str>| s.map(|s| format!(" {s}")).unwrap_or_default();
        let pipeline_status = m.pipeline.as_ref().map(|s| format!("CI {}", name(s)));
        let label = format!(
            "{num} {title}{}{} {branch} {}{} {when}{}",
            opt(draft),
            opt(state.map(|s| s.0)),
            m.author,
            opt(approvals.as_deref()),
            opt(pipeline_status.as_deref()),
        );
        let (repo, n) = (self.repo.clone().unwrap_or_default(), m.number);
        let tooltip = match &pipeline_status {
            Some(status) => format!("{} · {status}", m.title),
            None => m.title.clone(),
        };
        let explanation = pipeline_explanation(m.pipeline.as_ref());
        let approved = format!("Approved by {}", m.approved_by.join(", "));
        let pipeline = m.pipeline.as_ref().zip(pipeline_status).map(|(s, label)| {
            div()
                .id("pipeline")
                .test_support()
                .aria_label(label.clone())
                .flex_none()
                .text_color(color(s, cx))
                .text_size(text::label())
                .font_weight(FontWeight::SEMIBOLD)
                .child(format!("{} {label}", glyph(s)))
        });
        let tag = |(text, ink, edge): (&'static str, Hsla, Hsla)| {
            div()
                .flex_none()
                .px(ui::space::SM)
                .border_1()
                .border_color(edge)
                .rounded(radius::BADGE)
                .text_color(ink)
                .text_size(text::label())
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
        };
        let line = || div().flex().items_center().gap(ui::space::SM).min_w_0();
        ui::row(("mr", n), shown, cx)
            .test_support()
            .role(Role::ListItem)
            .aria_label(label)
            .aria_description(explanation)
            .track_focus(focus)
            .focus_visible(|s| s.border_color(t.selected_ring))
            .aria_selected(shown)
            .flex_col()
            .items_stretch()
            .gap(ui::space::XXS)
            .mx(ui::space::SM)
            .mb(ui::space::XXS)
            .py(ui::space::SM)
            .border_1()
            .border_color(if shown {
                t.selected_ring
            } else {
                transparent_black()
            })
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .on_hint_click(move |_, w, cx| {
                let loc = location(repo.clone(), n);
                nav::visit(cx, &loc);
                crate::dock::open_companion(loc.into(), true, w, cx);
            })
            .child(
                line()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(
                        div()
                            .flex_none()
                            .text_color(t.muted)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(num),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .children(draft.map(|d| tag((d, t.muted, t.line))))
                    .children(state.map(tag))
                    .children(pipeline),
            )
            .child(
                line()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(
                        div()
                            .min_w_0()
                            .max_w(relative(0.6))
                            .truncate()
                            .child(branch),
                    )
                    .child(div().min_w_0().truncate().child(m.author.clone()))
                    .children(approvals.map(|a| {
                        div()
                            .id("approvals")
                            .flex_none()
                            .text_color(t.success)
                            .font_weight(FontWeight::SEMIBOLD)
                            .tooltip(move |window, cx| {
                                Tooltip::new(approved.clone()).build(window, cx)
                            })
                            .child(a)
                    }))
                    .child(div().flex_none().ml_auto().child(when)),
            )
    }
}

impl Render for MrList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let mrs = self.mrs.as_ref().map(|m| m.read(cx));
        let (value, error) = (
            mrs.and_then(|m| m.value.clone()),
            mrs.and_then(|m| m.error.clone()),
        );
        let loaded = mrs.is_some_and(|m| m.at.is_some());
        let query = self.query.read(cx).value().to_string();
        let shown = match Workspace::get(cx).shown() {
            Some(Doc::Mr { repo, number }) if self.repo.as_ref() == Some(repo) => Some(*number),
            _ => None,
        };
        let body = match (&self.repo, value.clone()) {
            (None, _) => note("mrs.note", "No repository", t.muted),
            (_, None) if !loaded => note("mrs.note", "Loading…", t.muted),
            (_, Some(Listed::Setup(s))) => setup_note("mrs.setup", "mrs.settings", s, cx),
            (_, None) => note("mrs.note", error.clone().unwrap_or_default(), t.error),
            (_, Some(Listed::Mrs(mrs))) => {
                let numbers: HashSet<_> = mrs.iter().map(|mr| mr.number).collect();
                self.row_focus.retain(|number, _| numbers.contains(number));
                let keyed: Vec<_> = mrs
                    .iter()
                    .map(|m| {
                        let text = format!(
                            "{} {} {} {} {}",
                            number(m),
                            m.title,
                            m.author,
                            m.source_branch,
                            m.target_branch
                        );
                        (text, m)
                    })
                    .collect();
                let hits = fuzzy::filter(&keyed, &query, |k| &k.0);
                match (hits.is_empty(), query.is_empty()) {
                    (true, true) => note("mrs.note", "No merge requests", t.muted),
                    (true, false) => note("mrs.note", "No merge requests match", t.muted),
                    _ => {
                        let rows = div()
                            .id("mrs.rows")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(hits.iter().map(|h| {
                                let m = h.item.1;
                                let (handle, _, _) =
                                    self.row_focus.entry(m.number).or_insert_with(|| {
                                        let focus = cx.focus_handle().tab_stop(true);
                                        let on =
                                            cx.on_focus(&focus, window, |_, _, cx| cx.notify());
                                        let off =
                                            cx.on_blur(&focus, window, |_, _, cx| cx.notify());
                                        (focus, on, off)
                                    });
                                let handle = handle.clone();
                                self.row(m, shown == Some(m.number), &handle, cx)
                            }));
                        let explanation = window
                            .last_input_was_keyboard()
                            .then(|| {
                                hits.iter()
                                    .find(|h| {
                                        self.row_focus
                                            .get(&h.item.1.number)
                                            .is_some_and(|(handle, _, _)| handle.is_focused(window))
                                    })
                                    .map(|h| pipeline_explanation(h.item.1.pipeline.as_ref()))
                            })
                            .flatten();
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .child(rows)
                            .child(
                                div()
                                    .id("mrs.footer")
                                    .test_support()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .h(theme::forge::mr_footer())
                                    .px(ui::space::MD)
                                    .border_t_1()
                                    .border_color(t.line)
                                    .min_w_0()
                                    .overflow_hidden()
                                    .when_some(explanation, |d, text| {
                                        d.child(
                                            div()
                                                .id("pipeline.explanation")
                                                .test_support()
                                                .aria_label(text)
                                                .min_w_0()
                                                .truncate()
                                                .text_size(text::small())
                                                .text_color(t.muted)
                                                .child(text),
                                        )
                                    }),
                            )
                            .into_any_element()
                    }
                }
            }
        };
        let stale = error.filter(|_| value.is_some()).map(|e| {
            let tip = e.clone();
            div()
                .id("mrs.stale")
                .test_support()
                .aria_label(e.clone())
                .flex_none()
                .px(ui::space::XL)
                .pb(ui::space::SM)
                .text_size(text::label())
                .text_color(t.error)
                .truncate()
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(e)
        });
        div()
            .flex()
            .flex_col()
            .size_full()
            .pb(ui::space::SM)
            .child(self.header(cx))
            .when(self.repo.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .min_w_0()
                        .gap(ui::space::SM)
                        .px(ui::space::MD)
                        .py(ui::space::MD)
                        .text_size(text::small())
                        .child(
                            Input::new(&self.query)
                                .id("mrs.search")
                                .small()
                                .flex_1()
                                .min_w_0(),
                        )
                        // The kit's Select fills its parent whatever its own width.
                        .child(div().flex_none().w(theme::forge::mr_filter()).child(
                            ui::key_hints::hint_select(
                                Select::new(&self.pick).id("mrs.filter").small(),
                                &self.pick,
                            ),
                        )),
                )
            })
            .children(stale)
            .child(body)
    }
}
