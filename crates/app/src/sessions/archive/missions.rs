//! The list of missions with its filters.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::rc::Rc;

use detached_core::sessions::ledger::Line;
use detached_core::usage::Totals;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{Machine, ScopeId};
use kernel::resource::Known;
use kernel::workspace::Workspace;
use kit::basis::{Icon, column, row, small, tiny};
use kit::controls::{Menu, button, icon_button, item, menu, menu_button, search, select, tip};
use kit::fmt::tokens;
use kit::fuzzy;
use kit::patterns::{Sort, col, empty, table};
use kit::theme::Tone;
use kit::tokens::space;

use super::bulk::has_trees;
use super::{Archive, Shelf};
use crate::actions;
use crate::keymap::act_item;
use crate::usage::{cost, cost_source};

const AGES: [(&str, i64); 3] = [
    ("Older than 30 days…", 30),
    ("Older than 90 days…", 90),
    ("Older than a year…", 365),
];
const DAY_MS: i64 = 86_400_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    Live,
    Archived,
    Deleted,
}

impl State {
    const ALL: [State; 3] = [State::Live, State::Archived, State::Deleted];

    pub(super) fn word(self) -> &'static str {
        match self {
            State::Live => "Live",
            State::Archived => "Archived",
            State::Deleted => "Deleted",
        }
    }
}

/// A mission of one of the machines.
#[derive(Clone)]
pub(super) struct Entry {
    pub(super) scope: ScopeId,
    pub(super) machine: SharedString,
    pub(super) line: Line,
}

impl Entry {
    pub(super) fn state(&self) -> State {
        match (self.line.deleted, self.line.archived) {
            (Some(_), _) => State::Deleted,
            (None, Some(_)) => State::Archived,
            (None, None) => State::Live,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Column {
    Name,
    State,
    Repositories,
    Machine,
    Date,
    Tokens,
    Cost,
    More,
}

pub(super) struct Filter {
    state: Option<State>,
    repo: Option<String>,
    machine: Option<Machine>,
    by: Column,
    sort: Sort,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            state: None,
            repo: None,
            machine: None,
            by: Column::Date,
            sort: Sort::Down,
        }
    }
}

impl Filter {
    fn lets(&self, entry: &Entry, words: &str) -> bool {
        let texts = std::iter::once(&entry.line.name).chain(&entry.line.repos);
        let texts: Vec<_> = texts.map(String::as_str).collect();
        self.state.is_none_or(|s| s == entry.state())
            && (self.repo.as_ref()).is_none_or(|r| entry.line.repos.contains(r))
            && (self.machine.as_ref()).is_none_or(|m| *m == entry.scope.machine)
            && fuzzy::among(words, &texts)
    }

    fn compare(&self, a: &Entry, b: &Entry) -> Ordering {
        let spent = |t: &Totals| t.reported_cost.unwrap_or(0.) + t.estimated_cost.unwrap_or(0.);
        let (x, y) = (&a.line, &b.line);
        let order = match self.by {
            Column::Name => x.name.to_lowercase().cmp(&y.name.to_lowercase()),
            Column::State => a.state().word().cmp(b.state().word()),
            Column::Repositories => x.repos.cmp(&y.repos),
            Column::Machine => a.machine.cmp(&b.machine),
            Column::Tokens => x.spent.total_tokens().cmp(&y.spent.total_tokens()),
            Column::Cost => spent(&x.spent).total_cmp(&spent(&y.spent)),
            Column::Date | Column::More => x.at().cmp(&y.at()),
        };
        let order = if self.sort == Sort::Down {
            order.reverse()
        } else {
            order
        };
        order.then_with(|| y.at().cmp(&x.at()))
    }

    fn sort_by(&mut self, column: Column) {
        if column == Column::More {
            return;
        }
        let down = matches!(column, Column::Date | Column::Tokens | Column::Cost);
        self.sort = match (self.by == column, self.sort) {
            (true, Sort::Down) => Sort::Up,
            (true, Sort::Up) => Sort::Down,
            (false, _) if down => Sort::Down,
            (false, _) => Sort::Up,
        };
        self.by = column;
    }
}

fn cells(
    n: usize,
    entry: &Entry,
    columns: &[Column],
    this: &gpui_kit::WeakEntity<Archive>,
) -> Vec<AnyElement> {
    let line = &entry.line;
    let repos = line.repos.join(", ");
    let words = format!(
        "{} · {} · {repos} · {} tokens · {}",
        line.name,
        entry.state().word(),
        tokens(line.spent.total_tokens()),
        cost(&line.spent)
    );
    let cell = |column: &Column| match column {
        Column::Name => div()
            .id(("history.mission", n))
            .test_support()
            .aria_label(words.clone())
            .min_w_0()
            .tooltip(tip(line.name.clone()))
            .child(small(line.name.clone()).when(entry.state() == State::Deleted, |t| t.dim()))
            .into_any_element(),
        Column::State => small(entry.state().word())
            .tone(match entry.state() {
                State::Live => Tone::Ink,
                _ => Tone::Dim,
            })
            .into_any_element(),
        Column::Repositories => div()
            .id(("repos", n))
            .min_w_0()
            .when(!repos.is_empty(), |d| d.tooltip(tip(repos.clone())))
            .child(small(repos.clone()).dim())
            .into_any_element(),
        Column::Machine => small(entry.machine.clone()).dim().into_any_element(),
        Column::Date => {
            let now = detached_core::os::now();
            let at = line.at() / 1000;
            div()
                .id(("date", n))
                .tooltip(tip(crate::util::when(at)))
                .child(small(crate::util::ago(at, now)).dim())
                .into_any_element()
        }
        Column::Tokens => small(tokens(line.spent.total_tokens()))
            .dim()
            .into_any_element(),
        Column::Cost => div()
            .id(("cost", n))
            .tooltip(tip(cost_source(&line.spent)))
            .child(small(cost(&line.spent)).dim())
            .into_any_element(),
        Column::More => {
            let (this, entry) = (this.clone(), entry.clone());
            let more = icon_button(("history.more", n), Icon::More, "More");
            let more = menu_button(more, move |cx| {
                this.update(cx, |this, cx| this.acts(&entry, cx))
                    .unwrap_or_else(|_| menu())
            });
            div()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(more)
                .into_any_element()
        }
    };
    columns.iter().map(cell).collect()
}

impl Archive {
    /// Clears repository or machine filters whose choice is no longer available.
    pub(super) fn prune_filter(&mut self, cx: &mut Context<Self>) {
        if self.shelves.len() <= 1
            || self.filter.machine.as_ref().is_some_and(|machine| {
                !self
                    .shelves
                    .iter()
                    .any(|s| s.machine.scope.id().machine == *machine)
            })
        {
            self.filter.machine = None;
        }
        if let Some(repo) = &self.filter.repo {
            let loaded = self.shelves.iter().all(|s| {
                let record = s.record.read(cx);
                record.value.is_some() || !record.loading()
            });
            if loaded && !repos(&self.entries(cx)).contains(repo) {
                self.filter.repo = None;
            }
        }
    }

    /// Every mission of every machine that answered now or before.
    pub(super) fn entries(&self, cx: &App) -> Vec<Entry> {
        let shelf = |shelf: &super::Shelf| {
            let entry = |line: &Line| Entry {
                scope: ScopeId {
                    machine: shelf.machine.scope.id().machine.clone(),
                    workspace: line.workspace.clone(),
                },
                machine: shelf.machine.name.clone(),
                line: line.clone(),
            };
            let record = shelf.record.read(cx).value.iter();
            record.flat_map(|r| &r.lines).map(entry).collect::<Vec<_>>()
        };
        self.shelves.iter().flat_map(shelf).collect()
    }

    fn shown(&self, all: &[Entry], cx: &App) -> Vec<Entry> {
        let words = self.words.read(cx).value();
        let mut shown: Vec<_> = all
            .iter()
            .filter(|e| self.filter.lets(e, &words))
            .cloned()
            .collect();
        shown.sort_by(|a, b| self.filter.compare(a, b));
        shown
    }

    /// The machines that do not answer, on one line.
    fn away(&self, cx: &App) -> Option<String> {
        let (mut off, mut lines) = (vec![], vec![]);
        for shelf in &self.shelves {
            let (name, record) = (&shelf.machine.name, shelf.record.read(cx));
            let live =
                shelf.machine.scope.is_connected() && record.value.as_ref().is_none_or(|r| !r.kept);
            match (live, &record.value) {
                (true, _) => lines.extend(record.error.as_ref().map(|e| format!("{name}: {e}"))),
                (_, Some(r)) => {
                    off.push(format!("{name} (as of {})", crate::util::when(r.at)));
                }
                (_, None) => off.push(name.to_string()),
            }
        }
        lines.extend((!off.is_empty()).then(|| format!("Not connected: {}", off.join(", "))));
        (!lines.is_empty()).then(|| lines.join(" · "))
    }

    pub(super) fn missions(&self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let all = self.entries(cx);
        let shown = self.shown(&all, cx);
        let loading = self.shelves.iter().any(|s| {
            let record = s.record.read(cx);
            record.value.is_none() && record.loading()
        });
        let filters = self.filters(&all, &shown, all.is_empty() && !loading, cx);
        let mut away = self.away(cx);
        let failed = |s: &Shelf| {
            s.machine.scope.is_connected() && matches!(s.record.read(cx).known(), Known::Failed(_))
        };
        let list = if !shown.is_empty() {
            div()
                .flex_1()
                .min_h_0()
                .child(self.list(shown.clone(), cx))
                .into_any_element()
        } else if loading {
            empty("Reading the missions…").into_any_element()
        } else if all.is_empty() && self.shelves.iter().any(failed) {
            let again = button("history.again", "Try again")
                .on_click(cx.listener(|this, _, _, cx| this.reload(cx)));
            empty(away.take().unwrap_or_default())
                .button(again)
                .into_any_element()
        } else if all.is_empty() {
            let new = button("history.new", "New mission")
                .on_click(|_, w, cx| actions::dispatch(w, cx, "mission.new"));
            empty("Missions show up here once you start one.")
                .button(new)
                .into_any_element()
        } else {
            empty("No mission matches.").into_any_element()
        };
        let away = away.map(|line| {
            div()
                .id("history.error")
                .test_support()
                .aria_label(line.clone())
                .flex_none()
                .child(tiny(line).faint().whole())
        });
        column()
            .size_full()
            .min_h_0()
            .gap(space::MD)
            .child(filters)
            .children((!shown.is_empty()).then(|| totals(&shown)))
            .child(list)
            .children(away)
            .into_any_element()
    }

    /// `none`: there is no mission to filter.
    fn filters(
        &self,
        all: &[Entry],
        shown: &[Entry],
        none: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.weak_entity();
        let pick = move |set: fn(&mut Filter, usize, &[Entry])| {
            let this = this.clone();
            move |n: usize, _: &mut Window, cx: &mut App| {
                _ = this.update(cx, |this, cx| {
                    let all = this.entries(cx);
                    set(&mut this.filter, n, &all);
                    cx.notify();
                });
            }
        };
        let states = std::iter::once("All states").chain(State::ALL.map(State::word));
        let state = select("history.state", "State", states)
            .picked(self.filter.state.map_or(0, |s| {
                1 + State::ALL.iter().position(|o| *o == s).unwrap_or(0)
            }))
            .on_pick(pick(|f, n, _| {
                f.state = n.checked_sub(1).map(|n| State::ALL[n]);
            }));
        let names = repos(all);
        let repo = self.filter.repo.as_ref();
        let at = repo.and_then(|r| names.iter().position(|name| name == r));
        let repo = select(
            "history.repository",
            "Repository",
            std::iter::once("All repositories".to_owned()).chain(names),
        )
        .picked(at.map_or(0, |n| n + 1))
        .on_pick(pick(|f, n, all| {
            f.repo = n.checked_sub(1).and_then(|n| repos(all).into_iter().nth(n));
        }));
        let machine = (self.shelves.len() > 1).then(|| {
            let ids: Vec<_> = self
                .shelves
                .iter()
                .map(|s| s.machine.scope.id().machine.clone())
                .collect();
            let names = self.shelves.iter().map(|s| s.machine.name.clone());
            let at = self
                .filter
                .machine
                .as_ref()
                .and_then(|m| ids.iter().position(|id| id == m));
            let this = cx.weak_entity();
            let options = std::iter::once("All machines".into()).chain(names);
            select("history.machine", "Machine", options)
                .picked(at.map_or(0, |n| n + 1))
                .on_pick(move |n, _, cx| {
                    _ = this.update(cx, |this, cx| {
                        this.filter.machine = n.checked_sub(1).and_then(|n| ids.get(n).cloned());
                        cx.notify();
                    });
                })
        });
        let this = cx.weak_entity();
        let archived: Vec<_> = shown
            .iter()
            .filter(|e| e.state() == State::Archived)
            .cloned()
            .collect();
        let more = icon_button("history.more", Icon::More, "More");
        let more = menu_button(more, move |cx| bulk_menu(&this, &archived, cx));
        let place = row().flex_none();
        if none {
            return place.justify_end().child(more).into_any_element();
        }
        place
            .child(div().flex_1().min_w_0().child(search(
                "history.search",
                &self.words,
                "Find a mission",
                cx,
            )))
            .child(state)
            .child(repo)
            .children(machine)
            .child(more)
            .into_any_element()
    }

    fn list(&self, shown: Vec<Entry>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut columns = vec![Column::Name, Column::State, Column::Repositories];
        if self.shelves.len() > 1 {
            columns.push(Column::Machine);
        }
        columns.extend([Column::Date, Column::Tokens, Column::Cost, Column::More]);
        let heads: Vec<_> = columns
            .iter()
            .map(|column| match column {
                Column::Name => col("Mission").share(2.),
                Column::State => col("State").letters(9).yields(3),
                Column::Repositories => col("Repositories").yields(1),
                Column::Machine => col("Machine").letters(12).yields(4),
                Column::Date => col("Date").letters(9).yields(2),
                Column::Tokens => col("Tokens").letters(9).right().yields(0),
                Column::Cost => col("Cost").letters(11).right(),
                Column::More => col("").letters(6).right().unsorted(),
            })
            .collect();
        let sorted = columns.iter().position(|c| *c == self.filter.by);
        let shown = Rc::new(shown);
        let (rows, picks) = (shown.clone(), shown.clone());
        let (this, sorts, opens) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        let by = columns.clone();
        table(
            "history.list",
            "Missions",
            heads,
            shown.len(),
            move |n, _, _| {
                let entry = rows.get(n);
                entry.map_or_else(Vec::new, |e| cells(n, e, &columns, &this))
            },
        )
        .sorted(sorted.unwrap_or(0), self.filter.sort)
        .on_sort(move |n, _, cx| {
            _ = sorts.update(cx, |this, cx| {
                this.filter.sort_by(by[n]);
                cx.notify();
            });
        })
        .on_pick(move |n, window, cx| {
            if let Some(entry) = picks.get(n).cloned() {
                _ = opens.update(cx, |this, cx| {
                    this.from_usage = false;
                    this.pick(entry, window, cx);
                    if this.open.is_some() {
                        window.focus(&this.focus, cx);
                    }
                });
            }
        })
    }

    pub(super) fn pick_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.shown(&self.entries(cx), cx).into_iter().next();
        if let Some(entry) = first {
            self.from_usage = false;
            self.pick(entry, window, cx);
            if self.open.is_some() {
                window.focus(&self.focus, cx);
            }
        }
    }

    /// Opens a live mission; reads an archived one; shows the line of a deleted one.
    pub(super) fn pick(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        match entry.state() {
            State::Live => cx.defer_in(window, move |_, window, cx| {
                enter(&entry, window, cx);
            }),
            _ => self.read(entry, cx),
        }
    }

    fn acts(&self, entry: &Entry, cx: &mut Context<Self>) -> Menu {
        let this = cx.weak_entity();
        let act = |id: &'static str,
                   label: &'static str,
                   f: fn(&mut Self, Entry, &mut Window, &mut Context<Self>)| {
            let (this, entry) = (this.clone(), entry.clone());
            item(id, label).on_click(move |window, cx| {
                _ = this.update(cx, |this, cx| f(this, entry.clone(), window, cx));
            })
        };
        let read = act("history.read", "Read its chats", |this, e, w, cx| {
            this.from_usage = false;
            this.read(e, cx);
            w.focus(&this.focus, cx);
        });
        match entry.state() {
            State::Live => menu()
                .item(act("history.open", "Open", Self::pick))
                .item(read),
            State::Archived => menu()
                .item(read)
                .item(act("history.bringBack", "Bring back", |this, e, w, cx| {
                    this.bring_back(&e, w, cx);
                }))
                .line()
                .item(
                    act(
                        "history.removeTrees",
                        "Remove worktrees…",
                        |this, e, window, cx| this.remove_trees(vec![e], window, cx),
                    )
                    .grey((!has_trees(entry, cx)).then_some("there are none")),
                )
                .item(
                    act("history.delete", "Delete…", |this, e, _, cx| {
                        this.ask_delete(vec![e], cx);
                    })
                    .danger(),
                ),
            State::Deleted => menu().item(
                act(
                    "history.erase",
                    "Erase this line…",
                    |this, e, window, cx| {
                        this.ask_erase(e, window, cx);
                    },
                )
                .danger(),
            ),
        }
    }
}

fn repos(all: &[Entry]) -> Vec<String> {
    let names: BTreeSet<_> = all.iter().flat_map(|e| &e.line.repos).collect();
    names.into_iter().cloned().collect()
}

/// Goes to the mission, in another workspace or on another machine too.
pub(super) fn enter(entry: &Entry, window: &mut Window, cx: &mut App) {
    if Workspace::get(cx).scope().id() == &entry.scope {
        super::super::api::resume(&entry.line.id, window, cx);
    } else {
        crate::repos::open_place(entry.scope.clone(), Some(entry.line.id.clone()), window, cx);
    }
}

fn totals(shown: &[Entry]) -> impl IntoElement {
    let mut sum = Totals::default();
    for Entry { line, .. } in shown {
        sum.add(&line.spent);
    }
    let words = format!(
        "{} · {} tokens · {}",
        kit::fmt::count(shown.len(), "mission", "missions"),
        tokens(sum.total_tokens()),
        cost(&sum)
    );
    div()
        .id("history.total")
        .test_support()
        .aria_label(words.clone())
        .flex_none()
        .child(tiny(words).faint())
}

fn bulk_menu(this: &gpui_kit::WeakEntity<Archive>, archived: &[Entry], cx: &App) -> Menu {
    let now = detached_core::os::now_ms() as i64;
    let delete = |id: String, label: &'static str, entries: Vec<Entry>| {
        let this = this.clone();
        item(gpui_kit::ElementId::Name(id.into()), label)
            .danger()
            .grey(entries.is_empty().then_some("none"))
            .on_click(move |_, cx| {
                _ = this.update(cx, |this, cx| this.ask_delete(entries.clone(), cx));
            })
    };
    let mut old = menu().item(delete(
        "history.deleteAll".into(),
        "All in the list…",
        archived.to_vec(),
    ));
    for (label, days) in AGES {
        let entries = archived.iter();
        let entries =
            entries.filter(|e| e.line.archived.is_some_and(|at| at <= now - days * DAY_MS));
        old = old.item(delete(
            format!("history.delete.{days}"),
            label,
            entries.cloned().collect(),
        ));
    }
    let (trees, chats) = (this.clone(), this.clone());
    let entries = archived.to_vec();
    menu()
        .item(
            item("history.chats", "Chats without a mission").on_click(move |w, cx| {
                _ = chats.update(cx, |this, cx| {
                    this.read_loose(cx);
                    w.focus(&this.focus, cx);
                });
            }),
        )
        .line()
        .item(act_item("work.finishAll", "Finish every mission…", cx))
        .item(
            item("history.removeAll", "Remove worktrees of archived…")
                .grey(entries.is_empty().then_some("none"))
                .on_click(move |window, cx| {
                    _ = trees.update(cx, |this, cx| {
                        this.remove_trees(entries.clone(), window, cx);
                    });
                }),
        )
        .item(item("history.deleteOld", "Delete archived").inside(old))
}
