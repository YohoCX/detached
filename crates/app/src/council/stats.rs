//! The Stats page: the one change the numbers suggest and the dispositions by role, lens, model,
//! mode and verifier.

use std::{cell::RefCell, collections::HashMap, time::Instant};

use detached_core::council::stats::{self, By, DebateCompare, Stats};
use gpui_kit::{Div, FocusHandle, Role};

use super::*;

pub(super) struct StatsDocs;
impl DocKind for StatsDocs {
    fn category(&self, _: &Doc) -> &'static str {
        "chats"
    }
    fn view(&self, doc: &mut Doc, read_only: bool, _: &mut Window, cx: &mut App) -> AnyView {
        let Doc::CouncilStats { repo } = doc else {
            unreachable!()
        };
        cx.new(|cx| StatsView {
            rounds: Interest::view(kernel::council::rounds_view(cx, repo, read_only), cx),
            at: None,
            stats: None,
            comparisons: Vec::new(),
            expanded: None,
            detail_focus: RefCell::new(HashMap::new()),
        })
        .into()
    }
    fn id(&self, doc: &Doc) -> SharedString {
        let Doc::CouncilStats { repo } = doc else {
            unreachable!()
        };
        format!("doc.council-stats.{repo}").into()
    }
    fn title(&self, _: &Doc, _: Option<&AnyView>, _: &App) -> SharedString {
        "Council stats".into()
    }
}

pub fn open(repo: &str, cx: &mut App) {
    let doc = Doc::CouncilStats { repo: repo.into() };
    Workspace::global(cx).update(cx, |w, cx| w.show(doc, cx));
}

struct StatsView {
    rounds: Interest<Rounds>,
    /// When the rounds the numbers come from loaded.
    at: Option<Instant>,
    stats: Option<Stats>,
    comparisons: Vec<DebateCompare>,
    expanded: Option<(By, String)>,
    detail_focus: RefCell<HashMap<SharedString, FocusHandle>>,
}

fn pct(a: usize, n: usize) -> String {
    match n {
        0 => "–".into(),
        n => format!("{}%", a * 100 / n),
    }
}

impl StatsView {
    fn table(&self, stats: &Stats, by: By, cx: &Context<Self>) -> Option<Div> {
        let mut rows = stats
            .iter()
            .filter(|((group, _), _)| *group == by)
            .peekable();
        rows.peek()?;
        let (title, raised) = match by {
            By::Role => ("By role", "raised"),
            By::Lens => ("By lens", "raised"),
            By::Model => ("By model", "raised"),
            By::Mode => ("By mode", "raised"),
            By::Verifier => ("By verifier", "judged"),
        };
        let slug = format!("{by:?}").to_lowercase();
        let t = theme(cx);
        Some(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .px(space::SM)
                        .pb(space::XS)
                        .text_size(text::label())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child(title.to_uppercase()),
                )
                .children(rows.map(|((_, key), r)| {
                    let summary = format!(
                        "{} {raised} · {} fixed · {} dismissed",
                        r.raised,
                        pct(r.fixed, r.raised),
                        pct(r.dismissed, r.raised)
                    );
                    let expanded = self
                        .expanded
                        .as_ref()
                        .is_some_and(|(b, k)| *b == by && k == key);
                    let selection = (by, key.clone());
                    let id = SharedString::from(format!("council.stats.{slug}.{key}"));
                    let button_id = SharedString::from(format!("{id}.details"));
                    let focus = self
                        .detail_focus
                        .borrow_mut()
                        .entry(id.clone())
                        .or_insert_with(|| cx.focus_handle().tab_stop(true))
                        .clone();
                    let metrics = [
                        format!("{} deferred", r.deferred),
                        format!("{} open", r.open()),
                        format!("{} set aside", r.aside),
                        format!(
                            "{} tokens per fix",
                            r.per_fixed().map_or("–".into(), ui::fmt::tokens)
                        ),
                        format!(
                            "{} confirmed by verify and then dismissed",
                            r.false_confirms
                        ),
                    ];
                    let reason = r
                        .reason()
                        .map(|reason| format!("Most frequent dismissal reason: {reason}"));
                    let description = if expanded {
                        std::iter::once(summary.as_str())
                            .chain(metrics.iter().map(String::as_str))
                            .chain(reason.as_deref())
                            .collect::<Vec<_>>()
                            .join(". ")
                    } else {
                        summary.clone()
                    };
                    let key_id = SharedString::from(format!("{id}.key"));
                    let summary_id = SharedString::from(format!("{id}.summary"));
                    let key_tip = SharedString::from(key.clone());
                    div()
                        .id(id)
                        .test_support()
                        .aria_label(format!("{key} · {summary}"))
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .border_b_1()
                        .border_color(t.line)
                        .child(
                            div()
                                .id(button_id)
                                .test_support()
                                .role(Role::Button)
                                .track_focus(&focus)
                                .border_1()
                                .border_color(gpui_kit::transparent_black())
                                .focus_visible(|s| s.border_color(t.selected_ring))
                                .aria_description(description)
                                .aria_label(format!(
                                    "{} details for {key}",
                                    if expanded { "Hide" } else { "Show" }
                                ))
                                .aria_expanded(expanded)
                                .cursor_pointer()
                                .flex()
                                .min_w_0()
                                .overflow_hidden()
                                .items_center()
                                .gap(space::SM)
                                .px(space::SM)
                                .py(space::XS)
                                .rounded(theme::radius::ITEM)
                                .hover(|s| s.bg(t.hover))
                                .when(expanded, |d| d.bg(t.hover))
                                .on_hint_click(cx.listener(move |v, _, _, cx| {
                                    v.expanded = (!expanded).then(|| selection.clone());
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .flex_none()
                                        .text_color(t.muted)
                                        .child(ui::tree::chevron(expanded)),
                                )
                                .child(
                                    div()
                                        .id(key_id)
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .tooltip(move |window, cx| {
                                            Tooltip::new(key_tip.clone()).build(window, cx)
                                        })
                                        .child(key.clone()),
                                )
                                .child(
                                    div()
                                        .id(summary_id)
                                        .test_support()
                                        .flex_none()
                                        .whitespace_nowrap()
                                        .text_size(text::small())
                                        .text_color(t.muted)
                                        .child(summary),
                                ),
                        )
                        .when(expanded, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(space::XS)
                                    .pl(space::XXL)
                                    .pr(space::SM)
                                    .pb(space::SM)
                                    .pt(space::XXS)
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap(space::SM)
                                            .text_size(text::small())
                                            .text_color(t.muted)
                                            .children(metrics.into_iter().enumerate().map(
                                                |(i, metric)| {
                                                    div()
                                                        .id(("council.stats.metric", i))
                                                        .test_support()
                                                        .aria_label(metric.clone())
                                                        .child(metric)
                                                },
                                            )),
                                    )
                                    .when_some(reason, |d, reason| {
                                        d.child(
                                            div()
                                                .id("council.stats.reason")
                                                .test_support()
                                                .aria_label(reason.clone())
                                                .text_size(text::small())
                                                .child(reason),
                                        )
                                    }),
                            )
                        })
                })),
        )
    }
    fn sync_data(&mut self, cx: &Context<Self>) -> (Option<String>, bool) {
        let resource = self.rounds.read(cx);
        let error = resource.error.clone();
        let loading = resource.loading();
        if (error.is_none() && self.at != resource.at) || self.stats.is_none() {
            self.stats = resource
                .value
                .as_ref()
                .map(|value| stats::stats(&value.records));
            self.comparisons = resource
                .value
                .as_ref()
                .map(|value| stats::compare_debates(&value.records))
                .unwrap_or_default();
            if error.is_none() {
                self.at = resource.at;
            }
        }
        (error, loading)
    }

    fn debate_section(&self, cx: &App) -> Option<AnyElement> {
        if self.comparisons.is_empty() {
            return None;
        }
        let t = theme(cx);
        Some(
            div()
                .id("council.stats.debates")
                .test_support()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .px(space::SM)
                        .pb(space::XS)
                        .text_size(text::label())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child("DEBATE VS SINGLE SELF-CHECK"),
                )
                .children(self.comparisons.iter().map(|c| {
                    let id = SharedString::from(format!("council.stats.debate.{}", c.task));
                    let summary = format!(
                        "debate {} ({} unique, {}) vs single {} ({} unique, {}) · {} shared",
                        c.debate_findings,
                        c.debate_only,
                        ui::fmt::tokens(c.debate_tokens),
                        c.single_findings,
                        c.single_only,
                        ui::fmt::tokens(c.single_tokens),
                        c.shared
                    );
                    div()
                        .id(id)
                        .test_support()
                        .aria_label(format!("{} · {summary}", c.task))
                        .flex()
                        .min_w_0()
                        .overflow_hidden()
                        .items_center()
                        .gap(space::SM)
                        .px(space::SM)
                        .py(space::XS)
                        .border_b_1()
                        .border_color(t.line)
                        .child(div().flex_1().min_w_0().truncate().child(c.task.clone()))
                        .child(
                            div()
                                .flex_none()
                                .whitespace_nowrap()
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child(summary),
                        )
                }))
                .into_any_element(),
        )
    }
}

impl Render for StatsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (error, loading) = self.sync_data(cx);
        let t = theme(cx);
        let mut page = div()
            .id("council.stats")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::MD)
            .size_full()
            .min_w_0()
            .p(GAP)
            .overflow_y_scroll();
        if let Some(error) = error {
            page = page.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        div()
                            .text_color(t.error)
                            .child(format!("Couldn't load Stats: {error}")),
                    )
                    .when(!loading, |d| {
                        d.child(
                            ui::button("council.stats.retry", "Retry", cx)
                                .test_support()
                                .on_hint_click(cx.listener(|v, _, _, cx| v.rounds.refresh(cx))),
                        )
                    }),
            );
            if self.stats.is_some() {
                let label = self.at.map_or_else(
                    || "Showing previously loaded data".into(),
                    |at| {
                        let age = cx.background_executor().now().saturating_duration_since(at);
                        format!("Showing data from {} min ago", age.as_secs() / 60)
                    },
                );
                page = page.child(
                    div()
                        .id("council.stats.age")
                        .test_support()
                        .aria_label(label.clone())
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(label),
                );
            }
        }
        if loading {
            page = page.child(
                div()
                    .id("council.stats.loading")
                    .test_support()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(ui::spinner(t.accent))
                    .child(if self.stats.is_some() {
                        "Refreshing Stats…"
                    } else {
                        "Loading Stats…"
                    }),
            );
        }
        let Some(stats) = &self.stats else {
            return page;
        };
        if stats.is_empty() && self.comparisons.is_empty() {
            return page.child(
                ui::placeholder("No dispositions yet", cx)
                    .id("council.stats.empty")
                    .test_support()
                    .aria_label("No dispositions yet"),
            );
        }
        if let Some(section) = self.debate_section(cx) {
            page = page.child(section);
        }
        if stats.is_empty() {
            return page;
        }
        let say = stats::suggest(stats).unwrap_or_else(|| {
            "No change to suggest: none has five findings or more behind it.".into()
        });
        page.child(
            div()
                .id("council.stats.suggestion")
                .test_support()
                .aria_label(say.clone())
                .child(say),
        )
        .child(
            div()
                .pt(space::XS)
                .text_size(text::heading())
                .child("Dispositions"),
        )
        .children(
            [By::Role, By::Lens, By::Model, By::Mode, By::Verifier]
                .iter()
                .filter_map(|b| self.table(stats, *b, cx)),
        )
    }
}
