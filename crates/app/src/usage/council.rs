//! What Council's past rounds say in one repository: what became of the findings by role, lens,
//! model, mode and verifier, and what to change.

use std::time::Instant;

use detached_core::council::stats::{self, By, DebateCompare, Row, Stats};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, BorrowAppContext, Context, Global, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    div,
};
use kernel::council::Rounds;
use kernel::doc::Doc;
use kernel::resource::Interest;
use kit::basis::{Icon, column, row, scroll, small, tiny};
use kit::controls::button;
use kit::patterns::{banner, empty, list_row, section};
use kit::theme::Tone;
use kit::tokens::{CHEVRON, height, space};

use crate::dock::DocKind;

/// The repository somebody asked to see in Usage.
#[derive(Default)]
pub(super) struct Asked(pub Option<String>);

impl Global for Asked {}

/// Shows the statistics of `repo` in Usage.
pub fn open_council(repo: String, window: &mut Window, cx: &mut App) {
    cx.update_default_global(|asked: &mut Asked, _| asked.0 = Some(repo));
    crate::actions::dispatch(window, cx, "panel.usage");
}

/// The tab that had them before Usage did, in windows saved then.
pub(super) struct StatsDocs;

impl DocKind for StatsDocs {
    fn category(&self, _: &Doc) -> &'static str {
        "chats"
    }
    fn view(&self, doc: &mut Doc, read_only: bool, _: &mut Window, cx: &mut App) -> AnyView {
        let Doc::CouncilStats { repo } = doc else {
            unreachable!()
        };
        let rounds = kernel::council::rounds_view(cx, repo, read_only);
        cx.new(|cx| Reviews {
            alone: true,
            ..Reviews::of(Interest::view(rounds, cx))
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

pub(super) struct Reviews {
    rounds: Interest<Rounds>,
    /// When the rounds the numbers come from loaded.
    at: Option<Instant>,
    stats: Option<Stats>,
    comparisons: Vec<DebateCompare>,
    expanded: Option<(By, String)>,
    /// A page of its own, which scrolls.
    alone: bool,
}

impl Reviews {
    pub fn new(repo: &str, cx: &mut Context<Self>) -> Self {
        Self::of(Interest::view(kernel::council::rounds(cx, repo), cx))
    }

    fn of(rounds: Interest<Rounds>) -> Self {
        Self {
            rounds,
            at: None,
            stats: None,
            comparisons: Vec::new(),
            expanded: None,
            alone: false,
        }
    }

    /// Whether the repository had a round.
    pub fn any(&self, cx: &App) -> bool {
        (self.rounds.read(cx).value.as_ref()).is_some_and(|r| !r.records.is_empty())
    }

    /// Whether the rounds were read, or could not be.
    pub fn read(&self, cx: &App) -> bool {
        let rounds = self.rounds.read(cx);
        rounds.value.is_some() || rounds.error.is_some()
    }
}

fn pct(a: usize, n: usize) -> String {
    match n {
        0 => "–".into(),
        n => format!("{}%", a * 100 / n),
    }
}

/// What stands behind the shares of `r`.
fn metrics(r: &Row) -> [String; 5] {
    [
        format!("{} deferred", r.deferred),
        format!("{} open", r.open()),
        format!("{} set aside", r.aside),
        format!(
            "{} tokens per fix",
            r.per_fixed().map_or("–".into(), kit::fmt::tokens)
        ),
        format!(
            "{} confirmed by verify and then dismissed",
            r.false_confirms
        ),
    ]
}

fn details(r: &Row) -> impl IntoElement + use<> {
    let metrics = metrics(r).into_iter().enumerate().map(|(i, metric)| {
        div()
            .id(("council.stats.metric", i))
            .test_support()
            .aria_label(metric.clone())
            .child(tiny(metric).dim())
    });
    let reason = r.reason().map(|reason| {
        let reason = format!("Most frequent dismissal reason: {reason}");
        div()
            .id("council.stats.reason")
            .test_support()
            .aria_label(reason.clone())
            .child(tiny(reason).wraps())
    });
    column()
        .gap(space::XS)
        .pl(height::row())
        .pb(space::SM)
        .child(row().flex_wrap().gap(space::MD).children(metrics))
        .children(reason)
}

impl Reviews {
    fn table(&self, stats: &Stats, by: By, cx: &Context<Self>) -> Option<AnyElement> {
        let rows: Vec<_> = stats.iter().filter(|((of, _), _)| *of == by).collect();
        let (title, raised) = match by {
            By::Role => ("By role", "raised"),
            By::Lens => ("By lens", "raised"),
            By::Model => ("By model", "raised"),
            By::Mode => ("By mode", "raised"),
            By::Verifier => ("By verifier", "judged"),
        };
        let slug = format!("{by:?}").to_lowercase();
        let lines = rows.iter().map(|((_, key), r)| {
            let summary = format!(
                "{} {raised} · {} fixed · {} dismissed",
                r.raised,
                pct(r.fixed, r.raised),
                pct(r.dismissed, r.raised)
            );
            let of = (by, key.clone());
            let open = self.expanded.as_ref() == Some(&of);
            let id = SharedString::from(format!("council.stats.{slug}.{key}"));
            let line = list_row(id, key.clone())
                .says(format!("{key} · {summary}"))
                .tip(key.clone())
                .leading(if open { Icon::Down } else { Icon::Chevron }.size(CHEVRON))
                .aside(summary)
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.expanded = (!open).then(|| of.clone());
                    cx.notify();
                }));
            column()
                .gap_0()
                .child(line)
                .children(open.then(|| details(r)))
        });
        (!rows.is_empty()).then(|| {
            column()
                .gap(space::XS)
                .child(div().px(space::SM).child(tiny(title).faint()))
                .child(column().gap_0().children(lines))
                .into_any_element()
        })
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

    fn debates(&self) -> impl IntoElement + use<> {
        let rows = self.comparisons.iter().map(|c| {
            let summary = format!(
                "debate {} ({} unique, {}) vs single {} ({} unique, {}) · {} shared",
                c.debate_findings,
                c.debate_only,
                kit::fmt::tokens(c.debate_tokens),
                c.single_findings,
                c.single_only,
                kit::fmt::tokens(c.single_tokens),
                c.shared
            );
            let id = SharedString::from(format!("council.stats.debate.{}", c.task));
            list_row(id, c.task.clone())
                .says(format!("{} · {summary}", c.task))
                .under(summary)
        });
        div().id("council.stats.debates").test_support().child(
            section(
                "council.stats.debates.rows",
                "A debate against one self-check",
            )
            .rows(rows),
        )
    }

    /// Why the numbers are old or not there.
    fn trouble(
        &self,
        error: String,
        loading: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let failed = banner(
            "council.stats.error",
            format!("Could not read the rounds of Council: {error}"),
        );
        let failed = failed.tone(Tone::Bad);
        let retry = button("council.stats.retry", "Retry")
            .on_click(cx.listener(|v, _, _, cx| v.rounds.refresh(cx)));
        let failed = if loading {
            failed
        } else {
            failed.button(retry)
        };
        let age = self.stats.as_ref().map(|_| {
            let label = match self.at {
                Some(at) => {
                    let age = cx.background_executor().now().saturating_duration_since(at);
                    format!("Showing data from {} min ago", age.as_secs() / 60)
                }
                None => "Showing previously loaded data".into(),
            };
            div()
                .id("council.stats.age")
                .test_support()
                .aria_label(label.clone())
                .child(tiny(label).dim())
        });
        column().gap(space::XS).child(failed).children(age)
    }

    fn numbers(&self, stats: &Stats, cx: &Context<Self>) -> AnyElement {
        if stats.is_empty() && self.comparisons.is_empty() {
            const NONE: &str = "No finding was fixed or dismissed yet.";
            return div()
                .id("council.stats.empty")
                .test_support()
                .aria_label(NONE)
                .child(empty(NONE))
                .into_any_element();
        }
        let debates = (!self.comparisons.is_empty()).then(|| self.debates());
        let say = (!stats.is_empty()).then(|| {
            let say = stats::suggest(stats).unwrap_or_else(|| {
                "No change to suggest: none has five findings or more behind it.".into()
            });
            div()
                .id("council.stats.suggestion")
                .test_support()
                .aria_label(say.clone())
                .px(space::SM)
                .child(small(say).wraps())
        });
        let all = [By::Role, By::Lens, By::Model, By::Mode, By::Verifier];
        column()
            .gap(space::LG)
            .children(debates)
            .children(say)
            .children(all.into_iter().filter_map(|by| self.table(stats, by, cx)))
            .into_any_element()
    }
}

impl Render for Reviews {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (error, loading) = self.sync_data(cx);
        let trouble = error.map(|error| self.trouble(error, loading, cx));
        let loading = loading.then(|| {
            let words = match self.stats {
                Some(_) => "Reading the rounds again…",
                None => "Reading the rounds…",
            };
            div()
                .id("council.stats.loading")
                .test_support()
                .child(kit::controls::dot(Tone::Runs, words).worded())
        });
        let numbers = self.stats.as_ref().map(|stats| self.numbers(stats, cx));
        let page = column()
            .id("council.stats")
            .test_support()
            .min_w_0()
            .gap(space::MD)
            .children(trouble)
            .children(loading)
            .children(numbers);
        match self.alone {
            true => (div().size_full().min_w_0())
                .child(scroll("council.stats.scroll", page.p(space::SM)))
                .into_any_element(),
            false => page.into_any_element(),
        }
    }
}
