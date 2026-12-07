//! The Stats page: the one change the numbers suggest and the dispositions by role, lens, model,
//! mode and verifier.

use std::time::Instant;

use detached_core::council::stats::{self, By, Stats};
use gpui_kit::Div;

use super::live::tokens;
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
            expanded: None,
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
    expanded: Option<(By, String)>,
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
                .gap(space::XS)
                .child(
                    div()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(title),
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
                    div()
                        .id(id)
                        .test_support()
                        .aria_label(format!("{key} · {summary}"))
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .gap(space::XS)
                        .p(space::SM)
                        .rounded(theme::radius::ITEM)
                        .bg(t.header_bg)
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap(space::SM)
                                .child(div().min_w_0().child(key.clone()))
                                .child(
                                    div()
                                        .text_size(text::small())
                                        .text_color(t.muted)
                                        .child(summary),
                                )
                                .child(
                                    ui::button(
                                        button_id,
                                        if expanded { "Hide details" } else { "Details" },
                                        cx,
                                    )
                                    .test_support()
                                    .aria_label(format!(
                                        "{} details for {key}",
                                        if expanded { "Hide" } else { "Show" }
                                    ))
                                    .aria_expanded(expanded)
                                    .on_hint_click(
                                        cx.listener(move |v, _, _, cx| {
                                            v.expanded = (!expanded).then(|| selection.clone());
                                            cx.notify();
                                        }),
                                    ),
                                ),
                        )
                        .when(expanded, |d| {
                            let metrics = [
                                format!("{} deferred", r.deferred),
                                format!("{} open", r.open()),
                                format!("{} set aside", r.aside),
                                format!(
                                    "{} tokens per fix",
                                    r.per_fixed().map_or("–".into(), tokens)
                                ),
                                format!(
                                    "{} confirmed by verify and then dismissed",
                                    r.false_confirms
                                ),
                            ];
                            d.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(space::SM)
                                    .text_size(text::small())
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
                            .when_some(r.reason(), |d, reason| {
                                let reason = format!("Most frequent dismissal reason: {reason}");
                                d.child(
                                    div()
                                        .id("council.stats.reason")
                                        .test_support()
                                        .aria_label(reason.clone())
                                        .text_size(text::small())
                                        .child(reason),
                                )
                            })
                        })
                })),
        )
    }
}

impl Render for StatsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let resource = self.rounds.read(cx);
        let error = resource.error.clone();
        let loading = resource.loading();
        if error.is_none() && self.at != resource.at {
            self.stats = resource
                .value
                .as_ref()
                .map(|value| stats::stats(&value.records));
            self.at = resource.at;
        } else if self.stats.is_none() {
            self.stats = resource
                .value
                .as_ref()
                .map(|value| stats::stats(&value.records));
        }
        let t = theme(cx);
        let mut page = div()
            .id("council.stats")
            .test_support()
            .flex()
            .flex_col()
            .gap(GAP)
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
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(label),
                );
            }
        }
        if loading {
            page = page.child(
                div()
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
        if stats.is_empty() {
            return page.child(ui::placeholder("No dispositions yet", cx));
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
                .pt(GAP)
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
