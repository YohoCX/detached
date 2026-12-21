use std::collections::{HashMap, HashSet};

use detached_core::council::track::Fate;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
};
use kernel::council::{self, live};
use kernel::doc::Doc;
use kernel::resource::Interest;
use kernel::workspace::Workspace;

use super::{FAMILY, screen_repos, toggle_room};
use crate::{chat, council as app_council, dock};
use ui::key_hints::HintClick;
use ui::theme::{mono, segment};
use ui::{self, Row, Screen, Signal, space, text, theme};

struct CouncilState {
    rounds: HashMap<String, Interest<council::Rounds>>,
    _subs: [Subscription; 2],
}

impl CouncilState {
    fn new(cx: &mut Context<Self>) -> Self {
        let _subs = [
            Workspace::observe(cx, |this: &mut Self, cx| this.sync(cx)),
            live::observe_runs(cx),
        ];
        let mut this = Self {
            rounds: HashMap::new(),
            _subs,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let repos = screen_repos(cx);
        let active: HashSet<&str> = repos.iter().map(|r| r.path.as_str()).collect();
        self.rounds.retain(|p, _| active.contains(p.as_str()));
        for r in &repos {
            self.rounds
                .entry(r.path.clone())
                .or_insert_with(|| Interest::shared_view(council::rounds(cx, &r.path), cx));
        }
        cx.notify();
    }

    fn rows(&self, cx: &App) -> Vec<Row> {
        let w = Workspace::get(cx);
        let session = w.session_id();
        let repos = screen_repos(cx);
        let multi = repos.len() > 1;
        let mut rows = Vec::new();
        for run in live::all(cx) {
            let c = run.read(cx);
            if !matches!(c.phase, live::Phase::Preparing | live::Phase::Running)
                || c.start.session.as_deref().is_some_and(|s| s != session)
                || !repos
                    .iter()
                    .any(|r| w.path_key(&r.path) == w.path_key(&c.repo))
            {
                continue;
            }
            let doc = Doc::Council {
                repo: c.repo.clone(),
                task: c.task.clone(),
                round: c.run.clone(),
            };
            let repo_name = chat::label(&c.repo, cx);
            let mut row = Row::new(c.title())
                .id(format!("live\0{}\0{}\0{}", c.repo, c.task, c.run))
                .meta("running")
                .signal(Signal::Pulse)
                .open(move |window, cx| {
                    ui::overlay::close(window, cx);
                    dock::open_doc(doc.clone(), true, window, cx);
                });
            if multi {
                row = row.detail(repo_name);
            }
            rows.push(row);
        }
        for repo in &repos {
            let Some(rounds) = self
                .rounds
                .get(&repo.path)
                .and_then(|i| i.loaded(cx))
                .filter(|r| r.error.is_none())
                .and_then(|r| r.value.as_ref())
            else {
                continue;
            };
            for (task, entry) in &rounds.tasks {
                let Some(track) = entry.track.as_ref().filter(|t| !t.running) else {
                    continue;
                };
                for thread in track
                    .threads
                    .iter()
                    .filter(|t| matches!(t.fate, Fate::Open | Fate::FixReady))
                {
                    let Some((round, id)) = track
                        .rounds
                        .iter()
                        .zip(&thread.marks)
                        .rev()
                        .find_map(|(r, m)| Some((r, m.as_ref()?.finding()?)))
                    else {
                        continue;
                    };
                    if !rounds.belongs_to(task, round, &repo.path, Some(session), cx) {
                        continue;
                    }
                    let ready = thread.fate == Fate::FixReady;
                    let (r_repo, r_task, r_round, r_id) = (
                        repo.path.clone(),
                        task.clone(),
                        round.clone(),
                        id.to_string(),
                    );
                    let mut row = Row::new(thread.title.clone())
                        .id(format!("finding\0{}\0{task}\0{round}\0{id}", repo.path))
                        .meta(if ready { "fix ready" } else { "open" })
                        .signal(if ready { Signal::Ready } else { Signal::Wait })
                        .open(move |window, cx| {
                            ui::overlay::close(window, cx);
                            app_council::show_finding(&r_repo, &r_task, &r_round, Some(&r_id), cx);
                        });
                    if multi {
                        row = row.detail(repo.name.clone());
                    }
                    rows.push(row);
                }
            }
        }
        rows
    }

    fn detail(&self, row: &Row, cx: &App) -> AnyElement {
        let t = theme(cx);
        let mut parts = row.id.split('\0');
        match parts.next() {
            Some("live") => {
                let (Some(repo), Some(task), Some(round)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    return div().into_any_element();
                };
                let doc = Doc::Council {
                    repo: repo.to_owned(),
                    task: task.to_owned(),
                    round: round.to_owned(),
                };
                let live_info = live::all(cx).into_iter().find_map(|run| {
                    let c = run.read(cx);
                    (c.repo == repo && c.task == task && c.run == round)
                        .then(|| (c.title(), c.live.len()))
                });
                let title = live_info
                    .as_ref()
                    .map_or_else(|| row.label.to_string(), |(t, _)| t.clone());
                let seats = live_info.map_or(0, |(_, n)| n);
                let title_tip = SharedString::from(title.clone());
                div()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(space::SM)
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap(space::SM)
                                    .child(ui::signal_dot(Signal::Pulse, cx))
                                    .child(
                                        div()
                                            .id("room.council.liveTitle")
                                            .test_support()
                                            .min_w_0()
                                            .truncate()
                                            .tooltip(ui::tooltip::for_text(title_tip))
                                            .text_size(text::title())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.fg)
                                            .child(title),
                                    ),
                            )
                            .child(
                                ui::primary_button("room.council.openLive", "Open run", cx)
                                    .test_support()
                                    .flex_none()
                                    .h(segment::height())
                                    .on_hint_click(move |_, window, cx| {
                                        ui::overlay::close(window, cx);
                                        dock::open_doc(doc.clone(), true, window, cx);
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(format!(
                                "{} · {seats} active {}",
                                Workspace::get(cx).name_of(repo),
                                if seats == 1 { "seat" } else { "seats" }
                            )),
                    )
                    .into_any_element()
            }
            Some("finding") => {
                let (Some(repo), Some(task), Some(round), Some(id)) =
                    (parts.next(), parts.next(), parts.next(), parts.next())
                else {
                    return div().into_any_element();
                };
                let found = self
                    .rounds
                    .get(repo)
                    .and_then(|i| i.loaded(cx))
                    .and_then(|r| r.value.as_ref())
                    .and_then(|rounds| rounds.records.get(&(task.to_owned(), round.to_owned())))
                    .and_then(|rec| rec.findings.iter().find(|f| f.id == id))
                    .cloned();
                let (r_repo, r_task, r_round, r_id) = (
                    repo.to_owned(),
                    task.to_owned(),
                    round.to_owned(),
                    id.to_owned(),
                );
                div()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(space::SM)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(text::title())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(row.label.clone()),
                            )
                            .child(
                                ui::primary_button(
                                    "room.council.openFinding",
                                    "Inspect finding",
                                    cx,
                                )
                                .test_support()
                                .flex_none()
                                .h(segment::height())
                                .on_hint_click(
                                    move |_, window, cx| {
                                        ui::overlay::close(window, cx);
                                        app_council::show_finding(
                                            &r_repo,
                                            &r_task,
                                            &r_round,
                                            Some(&r_id),
                                            cx,
                                        );
                                    },
                                ),
                            ),
                    )
                    .when_some(found, |d, f| {
                        let loc = format!("{}:{}", f.finding.file, f.finding.line);
                        d.child(
                            div()
                                .font_family(mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(format!("{} · {loc}", Workspace::get(cx).name_of(repo))),
                        )
                        .when(!f.finding.quote.is_empty(), |d| {
                            d.child(
                                ui::card_inset(div(), cx)
                                    .p(space::SM)
                                    .font_family(mono(cx))
                                    .text_size(text::small())
                                    .text_color(t.fg)
                                    .child(f.finding.quote),
                            )
                        })
                        .child(
                            div()
                                .whitespace_normal()
                                .text_size(text::body())
                                .text_color(t.fg)
                                .child(f.finding.body),
                        )
                        .when_some(f.finding.fix, |d, fix| {
                            d.child(
                                ui::card_inset(div(), cx)
                                    .p(space::SM)
                                    .font_family(mono(cx))
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child(fix),
                            )
                        })
                    })
                    .into_any_element()
            }
            _ => div().into_any_element(),
        }
    }
}

pub(crate) fn toggle_council(window: &mut Window, cx: &mut App) {
    toggle_room(
        "room.council",
        |cx| {
            let state = cx.new(CouncilState::new);
            let rows_state = state.clone();
            let detail_state = state.clone();
            Screen::new("room.council", "Council")
                .action("room.council")
                .family(FAMILY)
                .empty("No open findings in this session.")
                .section("Findings", move |cx| rows_state.read(cx).rows(cx))
                .detail(move |row, _, cx| detail_state.read(cx).detail(row, cx))
                .screen_key("r", "Run Council", |window, cx| {
                    ui::overlay::close(window, cx);
                    dock::open("council", window, cx);
                })
                .open_tab("Open as tab", |window, cx| {
                    ui::overlay::close(window, cx);
                    dock::open("council", window, cx);
                })
                .watch(&state)
        },
        window,
        cx,
    );
}
