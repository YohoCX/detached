//! One mission of the past and what was said in it, or the chats that belong to no mission.

use detached_core::backend::Past;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{Earlier, HistoryEdit, Scope, ScopeId};
use kernel::workspace::Workspace;
use kit::basis::{Icon, column, list, row, small, title};
use kit::controls::{Button, button, select, tip};
use kit::fmt::tokens;
use kit::patterns::{empty, list_row, section};
use kit::theme::Tone;
use kit::tokens::space;

use super::bulk::has_trees;
use super::chats::{Chats, earlier};
use super::missions::{Entry, State, enter};
use super::note::{Notes, note, notes};
use super::{Archive, reach, transcript};
use crate::dock;
use crate::usage::{cost, cost_source};

/// What is read in place of the list of missions.
pub(super) struct Open {
    scope: ScopeId,
    /// None: chats of no mission, or a single one.
    pub(super) mission: Option<String>,
    chats: Option<Chats>,
    past: Option<Entity<transcript::Past>>,
    /// None where the workspace cannot be read.
    notes: Option<Notes>,
}

impl Archive {
    pub(super) fn sync_open(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else { return };
        let Some(scope) = reach(&open.scope, cx) else {
            return;
        };
        let has_mission = open.mission.is_some();
        if open.notes.is_none() && has_mission {
            open.notes = Some(notes(&scope, cx));
        }
        if open.chats.is_some() {
            let changed: fn(&mut Self, &mut Context<Self>) = match has_mission {
                true => Self::settle,
                false => |_, _| {},
            };
            let synced = open
                .chats
                .as_mut()
                .is_some_and(|chats| chats.sync(&scope, changed, cx));
            if synced && has_mission {
                self.settle(cx);
            }
            return;
        }
        let Some(id) = open.mission.clone() else {
            return;
        };
        let machine = open.scope.machine.clone();
        let deleted = self
            .entries(cx)
            .into_iter()
            .any(|e| e.scope.machine == machine && e.line.id == id && e.state() == State::Deleted);
        if !deleted {
            self.read_mission(scope, &id, cx);
        }
    }

    pub(super) fn read(&mut self, entry: Entry, cx: &mut Context<Self>) {
        self.wanted = None;
        self.nav += 1;
        match reach(&entry.scope, cx) {
            Some(scope) if entry.state() != State::Deleted => {
                self.read_mission(scope, &entry.line.id, cx);
            }
            scope => {
                self.open = Some(Open {
                    notes: scope.map(|scope| notes(&scope, cx)),
                    scope: entry.scope,
                    mission: Some(entry.line.id),
                    chats: None,
                    past: None,
                });
                cx.notify();
            }
        }
    }

    pub(super) fn read_mission(&mut self, scope: Scope, id: &str, cx: &mut Context<Self>) {
        self.wanted = None;
        self.open = Some(Open {
            chats: Some(Chats::of_mission(&scope, id, Self::settle, cx)),
            scope: scope.id().clone(),
            mission: Some(id.to_owned()),
            past: None,
            notes: Some(notes(&scope, cx)),
        });
        cx.notify();
    }

    pub(super) fn read_loose(&mut self, cx: &mut Context<Self>) {
        self.wanted = None;
        self.from_usage = false;
        self.nav += 1;
        let scope = Workspace::get(cx).scope().clone();
        self.open = Some(Open {
            chats: Some(Chats::of_none(&scope, |_, _| {}, cx)),
            scope: scope.id().clone(),
            mission: None,
            past: None,
            notes: None,
        });
        cx.notify();
    }

    pub(super) fn read_chat(
        &mut self,
        scope: Scope,
        target_ws: Option<String>,
        chat: Earlier,
        when: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        self.wanted = None;
        let id = scope.id().clone();
        let said = self.says_title(&chat, cx);
        let past = cx.new(|cx| {
            transcript::Past::new(scope, chat, when, cx)
                .in_workspace(target_ws)
                .untitled(said)
        });
        match &mut self.open {
            Some(open) if open.chats.is_some() => open.past = Some(past),
            open => {
                *open = Some(Open {
                    scope: id,
                    mission: None,
                    chats: None,
                    past: Some(past),
                    notes: None,
                });
            }
        }
        cx.notify();
    }

    /// Whether the mission's name or the choice of its chats above it says the chat's title.
    fn says_title(&self, chat: &Earlier, cx: &App) -> bool {
        let Some(open) = &self.open else { return false };
        let (Some(id), Some(chats)) = (&open.mission, &open.chats) else {
            return false;
        };
        let mut entries = self.entries(cx).into_iter();
        chats.all(cx).len() > 1 || entries.any(|e| e.line.id == *id && e.line.name == chat.title)
    }

    /// Shows a mission's latest chat once its chats are read.
    fn settle(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &self.open else { return };
        if open.past.is_none()
            && let Some(chats) = &open.chats
            && !chats.loading(cx)
            && let Some(latest) = chats.all(cx).first()
        {
            self.read_past(latest, cx);
        }
    }

    fn read_past(&mut self, past: &Past, cx: &mut Context<Self>) {
        let scope = self.open.as_ref().and_then(|open| reach(&open.scope, cx));
        if let Some(scope) = scope {
            let when = (past.modified / 1000) as i64;
            self.read_chat(scope, None, earlier(past), Some(when), cx);
        }
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.wanted = None;
        self.nav += 1;
        match &mut self.open {
            Some(open) if open.mission.is_none() && open.chats.is_some() && open.past.is_some() => {
                open.past = None;
                window.focus(&self.focus, cx);
            }
            open => {
                *open = None;
                if std::mem::take(&mut self.from_usage) {
                    crate::pages::open(crate::pages::USAGE, window, cx);
                } else {
                    self.words.update(cx, |words, cx| words.focus(window, cx));
                }
            }
        }
        cx.notify();
    }

    pub(super) fn reader(&self, cx: &mut Context<Self>) -> AnyElement {
        let back = button("history.back", "Back")
            .quiet()
            .icon(Icon::Back)
            .on_click(cx.listener(|this, _, window, cx| this.back(window, cx)));
        let place = column()
            .id("history.reader")
            .test_support()
            .track_focus(&self.focus)
            .size_full()
            .min_h_0()
            .gap(space::MD);
        let Some(open) = &self.open else {
            if self.wanted.is_some() {
                let head = row().flex_none().child(back);
                return place
                    .child(head)
                    .child(empty("Reading the mission…"))
                    .into_any_element();
            }
            return div().into_any_element();
        };
        if let Some(id) = &open.mission {
            let entry = self.entries(cx).into_iter();
            let entry = entry
                .into_iter()
                .find(|e| e.scope.machine == open.scope.machine && &e.line.id == id);
            let name = entry.as_ref().map(|e| e.line.name.clone());
            return place
                .aria_label(name.unwrap_or_default())
                .children(self.mission(back, entry, open, cx))
                .into_any_element();
        }
        let head = row().flex_none().child(back);
        match (&open.past, &open.chats) {
            (Some(past), _) => {
                let past = div().flex_1().min_h_0().child(past.clone());
                place.child(head).child(past).into_any_element()
            }
            (None, Some(chats)) => place.child(self.loose(head, chats, cx)).into_any_element(),
            (None, None) => place.child(head).into_any_element(),
        }
    }

    fn mission(
        &self,
        back: Button,
        entry: Option<Entry>,
        open: &Open,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let head = row().flex_none().child(back).child(div().flex_1());
        let Some(entry) = entry else {
            let words = match self.shelves.iter().any(|s| s.record.read(cx).loading()) {
                true => "Reading the mission…",
                false => "This mission is no longer there.",
            };
            return vec![head.into_any_element(), empty(words).into_any_element()];
        };
        let mut parts = vec![
            head.children(self.main_acts(&entry, cx)).into_any_element(),
            facts(&entry, cx),
        ];
        let notes = open.notes.as_ref();
        parts.extend(notes.and_then(|notes| note(notes, &entry.line.id, cx)));
        if entry.state() == State::Deleted {
            parts.push(empty("It was deleted. This is all that is left.").into_any_element());
            return parts;
        }
        let away = match reach(&entry.scope, cx) {
            Some(scope) => !scope.is_connected(),
            None => {
                !entry.scope.is_local()
                    && !self.shelves.iter().any(|s| {
                        s.machine.scope.id().machine == entry.scope.machine
                            && s.machine.scope.is_connected()
                    })
            }
        };
        if away && open.past.is_none() {
            let machine = &entry.machine;
            let words = format!("{machine} is not connected, so its chats cannot be read now.");
            parts.push(empty(words).id("history.away").into_any_element());
            return parts;
        }
        let Some(chats) = &open.chats else {
            let place = entry.scope.clone();
            parts.push(
                empty("Its chats are in another workspace of that machine.")
                    .button(button("history.openPlace", "Open that workspace").on_click(
                        move |_, window, cx| {
                            crate::repos::open_place(place.clone(), None, window, cx);
                        },
                    ))
                    .into_any_element(),
            );
            return parts;
        };
        let all = chats.all(cx);
        if all.len() > 1 {
            parts.push(pick_chat(all.clone(), open, cx));
        }
        let failed = errors(chats, cx);
        let whole = failed.is_empty();
        parts.extend(failed);
        parts.extend(match &open.past {
            Some(past) => {
                let past = div().flex_1().min_h_0().child(past.clone());
                Some(past.into_any_element())
            }
            None if chats.loading(cx) => Some(empty("Reading its chats…").into_any_element()),
            None => whole.then(|| empty("It has no saved chats.").into_any_element()),
        });
        parts
    }

    fn main_acts(&self, entry: &Entry, cx: &mut Context<Self>) -> Vec<Button> {
        let act = |id: &'static str, label: &'static str| button(id, label);
        let (first, second) = (entry.clone(), entry.clone());
        match entry.state() {
            State::Live => {
                vec![
                    act("history.open", "Open")
                        .main()
                        .on_click(move |_, window, cx| {
                            enter(&first, window, cx);
                        }),
                ]
            }
            State::Archived => vec![
                act("history.removeTrees", "Remove worktrees…")
                    .quiet()
                    .grey((!has_trees(entry, cx)).then_some("It has none on this disk"))
                    .on_click(cx.listener({
                        let entry = entry.clone();
                        move |this, _, window, cx| {
                            this.remove_trees(vec![entry.clone()], window, cx)
                        }
                    })),
                act("history.delete", "Delete…").on_click(cx.listener(move |this, _, _, cx| {
                    this.ask_delete(vec![second.clone()], cx);
                })),
                act("history.bringBack", "Bring back")
                    .main()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.bring_back(&first, window, cx);
                    })),
            ],
            State::Deleted => {
                vec![
                    act("history.erase", "Erase this line…").on_click(cx.listener(
                        move |this, _, window, cx| this.ask_erase(first.clone(), window, cx),
                    )),
                ]
            }
        }
    }

    /// The chats of no mission, and the tabs closed for good before missions were.
    fn loose(
        &self,
        head: gpui_kit::Div,
        chats: &Chats,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let all = chats.all(cx);
        let old = chats.left_over(cx);
        let scope = self.open.as_ref().map_or_else(
            || Workspace::get(cx).scope().id().clone(),
            |open| open.scope.clone(),
        );
        let clear = (!old.is_empty())
            .then(|| reach(&scope, cx))
            .flatten()
            .map(|scope| {
                button("archive.clear", "Clear…").on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.ask_clear(scope.clone(), old.clone(), window, cx);
                    },
                ))
            });
        let tabs = dock::archived_tabs(cx).into_iter().enumerate();
        let tabs: Vec<_> = tabs
            .filter_map(|(n, doc)| {
                let kind = dock::doc_kind(doc.kind(), cx)?;
                let row = list_row(("archive.savedTab", n), kind.title(&doc, None, cx));
                Some(row.on_click(move |_, window, cx| {
                    dock::open_archived(doc.clone(), window, cx);
                }))
            })
            .collect();
        let words = match (all.is_empty(), chats.loading(cx)) {
            (true, true) => Some("Reading the chats…"),
            (true, false) if tabs.is_empty() && chats.errors(cx).is_empty() => {
                Some("Every chat belongs to a mission.")
            }
            _ => None,
        };
        let count = all.len();
        let active = Workspace::get(cx).scope().id() == &scope;
        let this = cx.weak_entity();
        let rows = list("archive.chats", count, move |n, _, cx| {
            let past = all[n].clone();
            chat_row(n, past, &scope, active, this.clone(), cx)
        });
        column()
            .size_full()
            .min_h_0()
            .gap(space::MD)
            .child(head)
            .child(
                row()
                    .flex_none()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(title("Chats without a mission")),
                    )
                    .children(clear),
            )
            .children(errors(chats, cx))
            .children(words.map(empty))
            .when(count > 0, |d| d.child(div().flex_1().min_h_0().child(rows)))
            .when(!tabs.is_empty(), |d| {
                d.child(section("archive.savedTabs", "Closed tabs").rows(tabs))
            })
    }
}

fn chat_row(
    n: usize,
    past: Past,
    scope: &ScopeId,
    active: bool,
    this: gpui_kit::WeakEntity<Archive>,
    cx: &App,
) -> AnyElement {
    let folder = past.cwd.clone().unwrap_or_default();
    let about = format!(
        "{} · {} · {}",
        crate::chat::label_in(scope, &folder, cx),
        crate::chat::provider(&past.provider).name,
        crate::util::ago_text((past.modified / 1000) as i64, detached_core::os::now()),
    );
    let edit = (active && past.owned).then(|| HistoryEdit {
        provider: past.provider.clone(),
        repo: folder,
        id: past.id.clone(),
        archived: Some(!past.archived()),
    });
    let row = list_row(("archive.pastChat", n), past.title.clone())
        .under(about)
        .on_click(move |_, _, cx| {
            _ = this.update(cx, |this, cx| this.read_past(&past, cx));
        });
    row.when_some(edit, |row, edit| {
        row.menu(move |cx| crate::chat::history_menu(edit.clone(), cx))
    })
    .into_any_element()
}

fn pick_chat(all: Vec<Past>, open: &Open, cx: &mut Context<Archive>) -> AnyElement {
    let shown = open.past.as_ref().map(|p| p.read(cx).chat.id.clone());
    let at = all.iter().position(|p| Some(&p.id) == shown.as_ref());
    let this = cx.weak_entity();
    let names: Vec<_> = all.iter().map(|p| p.title.clone()).collect();
    let chats =
        select("history.chat", "Chat", names)
            .picked(at)
            .on_pick(move |n, _: &mut Window, cx| {
                _ = this.update(cx, |this, cx| this.read_past(&all[n], cx));
            });
    row().flex_none().child(chats).into_any_element()
}

/// What could not be read of `chats`, and a way to read them again.
fn errors(chats: &Chats, cx: &Context<Archive>) -> Vec<AnyElement> {
    let errors = chats.errors(cx);
    let again = (!errors.is_empty()).then(|| {
        let again = button("archive.retry", "Retry").on_click(cx.listener(|this, _, _, cx| {
            if let Some(chats) = this.open.as_ref().and_then(|open| open.chats.as_ref()) {
                chats.retry(cx);
            }
        }));
        row().flex_none().child(again).into_any_element()
    });
    let line = |(n, error): (usize, String)| {
        div()
            .id(("archive.error", n))
            .test_support()
            .aria_label(error.clone())
            .flex_none()
            .child(small(error).tone(Tone::Bad).wraps())
            .into_any_element()
    };
    errors
        .into_iter()
        .enumerate()
        .map(line)
        .chain(again)
        .collect()
}

fn facts(entry: &Entry, cx: &App) -> AnyElement {
    let line = &entry.line;
    let day = |at: i64| crate::util::when(at / 1000);
    let mut dates = vec![format!("Started {}", day(line.created))];
    dates.extend(line.archived.map(|at| format!("archived {}", day(at))));
    dates.extend(line.deleted.map(|at| format!("deleted {}", day(at))));
    let spent = [
        format!("{} tokens", tokens(line.spent.total_tokens())),
        cost(&line.spent),
        kit::fmt::count(line.spent.turns as usize, "turn", "turns"),
    ];
    let mut place: Vec<String> = vec![entry.machine.to_string()];
    if !line.repos.is_empty() {
        place.push(line.repos.join(", "));
    }
    let words = |id: &'static str, icon: Icon, words: String| {
        row()
            .id(id)
            .test_support()
            .aria_label(words.clone())
            .gap(space::ICON)
            .child(div().text_color(Tone::Dim.color(cx)).child(icon))
            .child(small(words).dim())
    };
    column()
        .flex_none()
        .gap(space::XS)
        .child(title(line.name.clone()))
        .child(words("history.when", Icon::History, dates.join(", ")))
        .child(words("history.where", Icon::Repo, place.join(" · ")))
        .child(
            words("history.spent", Icon::Chart, spent.join(" · "))
                .tooltip(tip(cost_source(&line.spent))),
        )
        .into_any_element()
}
