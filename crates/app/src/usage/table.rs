//! What the tokens went to, by agent, model, repository, mission, kind of work or chat.

use std::cmp::Ordering;
use std::rc::Rc;

use detached_core::usage::{GroupBy, Report, Row, SessionRow, Totals, provider_label};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kit::basis::{column, row, small, tiny};
use kit::controls::{segmented, tip};
use kit::fmt::{count, thousands, tokens, took_ms};
use kit::patterns::{Sort, col, empty, table};
use kit::tokens::{height, space};

use super::format::{
    cache, cache_cell, cache_tip, cost, cost_source, footnote, input_cell, input_tip, spent,
};
use super::view::UsageView;

/// The most chats a table shows; the CSV has them all.
const CHATS_MOST: usize = 100;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Group {
    Agent,
    Model,
    Repository,
    Mission,
    Work,
    Chat,
}

const GROUPS: [(Group, &str); 6] = [
    (Group::Agent, "Agents"),
    (Group::Model, "Models"),
    (Group::Repository, "Repositories"),
    (Group::Mission, "Missions"),
    (Group::Work, "Work"),
    (Group::Chat, "Chats"),
];

impl Group {
    pub(super) fn of(self) -> GroupBy {
        match self {
            Group::Agent => GroupBy::Provider,
            Group::Model => GroupBy::Model,
            Group::Repository => GroupBy::Repo,
            Group::Mission => GroupBy::Mission,
            Group::Work => GroupBy::Kind,
            Group::Chat => GroupBy::Session,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Order {
    column: usize,
    sort: Sort,
}

const INPUT: usize = 2;

impl Default for Order {
    fn default() -> Self {
        Self {
            column: INPUT,
            sort: Sort::Down,
        }
    }
}

impl Order {
    fn next(self, column: usize) -> Self {
        let sort = match (self.column == column, self.sort) {
            (true, Sort::Up) => Sort::Down,
            (true, Sort::Down) => Sort::Up,
            (false, _) if column == 0 => Sort::Up,
            (false, _) => Sort::Down,
        };
        Self { column, sort }
    }

    fn compare(self, a: (&str, &Totals), b: (&str, &Totals)) -> Ordering {
        let ((a_name, a), (b_name, b)) = (a, b);
        let order = match self.column {
            0 => a_name.to_lowercase().cmp(&b_name.to_lowercase()),
            1 => a.turns.cmp(&b.turns),
            INPUT => a.prompt_tokens().cmp(&b.prompt_tokens()),
            3 => a.output_tokens.cmp(&b.output_tokens),
            4 => cache(a).cmp(&cache(b)),
            5 => a.duration_ms.cmp(&b.duration_ms),
            _ => (spent(a).unwrap_or(-1.)).total_cmp(&spent(b).unwrap_or(-1.)),
        };
        match self.sort {
            Sort::Up => order,
            Sort::Down => order.reverse(),
        }
    }
}

/// The rows of every group but the chats.
pub(super) fn rows(report: &Report, group: Group, order: Order) -> Vec<&Row> {
    let rows = match group {
        Group::Agent => &report.by_provider,
        Group::Model => &report.by_model,
        Group::Repository => &report.by_repo,
        Group::Mission => &report.by_mission,
        Group::Work => &report.by_kind,
        Group::Chat => return vec![],
    };
    let mut rows: Vec<_> = rows.iter().collect();
    rows.sort_by(|a, b| order.compare((&a.label, &a.totals), (&b.label, &b.totals)));
    rows
}

pub(super) fn chats(report: &Report, order: Order) -> Vec<&SessionRow> {
    let mut rows: Vec<_> = report.by_session.iter().collect();
    rows.sort_by(|a, b| order.compare((&a.title, &a.totals), (&b.title, &b.totals)));
    rows.truncate(CHATS_MOST);
    rows
}

/// What a line shows: its name, more about it, its sums.
struct Shown {
    name: SharedString,
    more: SharedString,
    totals: Totals,
}

fn shown(report: &Report, group: Group, order: Order) -> Vec<Shown> {
    if group == Group::Chat {
        let chat = |c: &SessionRow| Shown {
            name: c.title.clone().into(),
            more: match &c.repo {
                Some(repo) => format!("{} · {repo}", provider_label(&c.provider)).into(),
                None => provider_label(&c.provider).into(),
            },
            totals: c.totals.clone(),
        };
        return chats(report, order).into_iter().map(chat).collect();
    }
    let more = |r: &Row| match group {
        Group::Repository => r.key.clone().into(),
        _ => SharedString::default(),
    };
    let rows = rows(report, group, order).into_iter().map(|r| Shown {
        name: r.label.clone().into(),
        more: more(r),
        totals: r.totals.clone(),
    });
    rows.collect()
}

fn cells(n: usize, line: &Shown) -> Vec<AnyElement> {
    let t = &line.totals;
    let (input, cache) = (input_cell(t), cache_cell(t));
    let words = format!(
        "{} · {} · {} tokens · {}",
        line.name,
        count(t.turns as usize, "turn", "turns"),
        tokens(t.total_tokens()),
        cost(t)
    );
    let split = format!(
        "in {input} · out {} · cache {cache}",
        tokens(t.output_tokens)
    );
    let name_tip = if line.more.is_empty() {
        line.name.clone()
    } else {
        format!("{} · {}", line.name, line.more).into()
    };
    let name = row()
        .id(("usage.row", n))
        .test_support()
        .aria_label(words)
        .aria_description(split)
        .flex_1()
        .min_w_0()
        .tooltip(tip(name_tip))
        .child(div().min_w_0().child(small(line.name.clone())))
        .child(
            div()
                .min_w_0()
                .flex_shrink(1e6)
                .child(tiny(line.more.clone()).faint().elides_middle()),
        );
    let number = |id: &'static str, words: String, more: Option<String>| {
        div()
            .id((id, n))
            .child(small(words).mono().dim())
            .when_some(more, |d, more| d.tooltip(tip(more)))
            .into_any_element()
    };
    vec![
        name.into_any_element(),
        number("turns", t.turns.to_string(), None),
        number("in", input, input_tip(t)),
        number("out", tokens(t.output_tokens), None),
        number("cache", cache, cache_tip(t)),
        number("time", took_ms(t.duration_ms), None),
        number("cost", cost(t), Some(cost_source(t))),
    ]
}

impl UsageView {
    pub(super) fn step_group(&mut self, back: bool, cx: &mut Context<Self>) {
        let len = GROUPS.len();
        let cur = GROUPS
            .iter()
            .position(|(g, _)| *g == self.group)
            .unwrap_or(0);
        let next = if back {
            (cur + len - 1) % len
        } else {
            (cur + 1) % len
        };
        self.group = GROUPS[next].0;
        cx.notify();
    }

    pub(super) fn table(&self, report: &Report, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let groups = segmented("usage.group", "Group by", GROUPS.map(|(_, name)| name))
            .picked(
                GROUPS
                    .iter()
                    .position(|(g, _)| *g == self.group)
                    .unwrap_or(0),
            )
            .on_pick(move |n, _, cx| {
                _ = this.update(cx, |v, cx| {
                    v.group = GROUPS[n].0;
                    cx.notify();
                });
            });
        let lines = Rc::new(shown(report, self.group, self.order));
        let count = lines.len();
        let number = |name: &'static str, letters| col(name).letters(letters).right();
        let columns = [
            col("Name"),
            number("Turns", 8).yields(3),
            number("Input", 10),
            number("Output", 10).yields(2),
            number("Cache", 10).yields(1),
            number("Time", 10).yields(0),
            number("Cost", 13),
        ];
        let this = cx.weak_entity();
        let sort = move |column, _: &mut _, cx: &mut App| {
            _ = this.update(cx, |v, cx| {
                v.order = v.order.next(column);
                cx.notify();
            });
        };
        let this = cx.weak_entity();
        let pick = move |n, _: &mut _, cx: &mut App| {
            _ = this.update(cx, |v, cx| v.picked(n, cx));
        };
        let opens = matches!(self.group, Group::Chat | Group::Mission);
        let table = table("usage.table", "Usage", columns, count, move |n, _, _| {
            lines.get(n).map(|line| cells(n, line)).unwrap_or_default()
        })
        .sorted(self.order.column, self.order.sort)
        .on_sort(sort)
        .when(opens, |t| t.on_pick(pick));
        let cut = (self.group == Group::Chat && report.by_session.len() > CHATS_MOST).then(|| {
            let note = format!(
                "The first {CHATS_MOST} of {}",
                thousands(report.by_session.len())
            );
            div()
                .id("usage.chats.more")
                .test_support()
                .aria_label(note.clone())
                .child(tiny(note).faint().wraps())
        });
        column()
            .gap(space::MD)
            .child(row().child(groups))
            .child(if count == 0 {
                empty("No turns in this period.").into_any_element()
            } else {
                div()
                    .h(height::row() * (count + 1) as f32 + space::SM)
                    .child(table)
                    .into_any_element()
            })
            .children(cut)
            .children(footnote(&report.totals).map(|note| {
                div()
                    .id("usage.cache.note")
                    .test_support()
                    .aria_label(note.clone())
                    .child(tiny(note).faint().wraps())
            }))
            .into_any_element()
    }
}
