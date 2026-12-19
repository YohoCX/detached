//! Room popup screens: Changes (Mod+3), Preview (Mod+4), Council (Mod+5), CI (Mod+I) and
//! Processes & Files (Mod+6). Their state lives in entities created on open and dropped on close.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use detached_core::council::track::Fate;
use detached_core::host::Op as ProcOp;
use detached_core::processes::Entry as ProcEntry;
use detached_core::sessions::MAIN;
use detached_core::types::{
    Content, Job, MergeRequest, MrState, Pipeline, PipelineStatus, RepoInfo, Side, Stage,
};
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, EntityId, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{FileData, FileSource, Machine, PreviewDocs};
use kernel::council::{self, live};
use kernel::doc::{DiffDoc, Doc, Location};
use kernel::forge as kforge;
use kernel::ports::{self as kports, Owner as PortOwner, Port};
use kernel::proc::{self as procs};
use kernel::repo::Repo;
use kernel::resource::{self, Interest, On, Policy};
use kernel::workspace::Workspace;

use super::changes::{WorkingChanges, status_code, status_signal};
use super::room;
use crate::files::{Links, markdown_options_in, show_diff};
use crate::remote::ports::{self as remote_ports, ForwardState};
use crate::{chat, council as app_council, dock, forge, processes, util};
use render::{Markdown, MarkdownMode, is_markdown};
use ui::key_hints::HintClick;
use ui::theme::{mono, room as room_size, segment};
use ui::{self, Row, Screen, Signal, radius, space, text, theme};

const FAMILY: &str = "room";

fn toggle_room(
    id: &'static str,
    build: impl FnOnce(&mut App) -> Screen,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(overlay) = ui::overlay::of(window, cx) else {
        return;
    };
    if overlay.read(cx).active() == Some(id) {
        overlay.update(cx, |o, cx| o.close(window, cx));
        return;
    }
    ui::screen::toggle(build(cx), window, cx);
}

pub(super) fn screen_repos(cx: &App) -> Vec<RepoInfo> {
    let w = Workspace::get(cx);
    if w.session_id() == MAIN {
        let focused = dock::active_repo(cx);
        w.session_repos()
            .iter()
            .find(|r| focused.as_deref() == Some(r.path.as_str()))
            .or_else(|| w.session_repos().first())
            .cloned()
            .into_iter()
            .collect()
    } else {
        w.session_repos().to_vec()
    }
}

fn build_changes_screen(cx: &mut App) -> Screen {
    let changes = cx.new(WorkingChanges::new);
    let repos = screen_repos(cx);
    let mut screen = Screen::new("room.changes", "Changes")
        .action("panel.changes")
        .family(FAMILY)
        .empty("No changes.")
        .open_label("Open diff")
        .detail_fixed();

    if repos.len() > 1 {
        let all = changes.clone();
        screen = screen.section("All", move |cx| all.read(cx).rows(None, cx));
        for repo in repos {
            let c = changes.clone();
            let path = repo.path;
            screen = screen.section(repo.name, move |cx| c.read(cx).rows(Some(&path), cx));
        }
    } else {
        let all = changes.clone();
        screen = screen.section("Changes", move |cx| all.read(cx).rows(None, cx));
    }

    let detail_changes = changes.clone();
    let empty_changes = changes.clone();
    let primary_changes = changes.clone();
    screen
        .detail(move |row, _, cx| {
            detail_changes.update(cx, |c, cx| c.select_row(&row.id, cx));
            detail_changes.clone().into_any_element()
        })
        .detail_empty(move |_, cx| {
            empty_changes.update(cx, WorkingChanges::show_empty);
            empty_changes.clone().into_any_element()
        })
        .open_tab("Open as tab", |window, cx| {
            ui::overlay::close(window, cx);
            dock::open("changes", window, cx);
        })
        .primary("Send notes", move |window, cx| {
            primary_changes.update(cx, |c, cx| c.submit_primary(window, cx));
        })
        .watch(&changes)
}

pub(crate) fn toggle_changes(window: &mut Window, cx: &mut App) {
    toggle_room("room.changes", build_changes_screen, window, cx);
}

pub(super) fn open_changes(window: &mut Window, cx: &mut App) {
    ui::overlay::close(window, cx);
    toggle_changes(window, cx);
}

type LoadedPreview = ((String, String), Result<Entity<Markdown>, String>);

struct PreviewState {
    docs: HashMap<String, Interest<PreviewDocs>>,
    selected: Option<(String, String)>,
    loaded: Option<LoadedPreview>,
    load: Option<Task<()>>,
    _workspace: Subscription,
}

impl PreviewState {
    fn new(cx: &mut Context<Self>) -> Self {
        let _workspace = Workspace::observe(cx, |this: &mut Self, cx| this.sync(cx));
        let mut this = Self {
            docs: HashMap::new(),
            selected: None,
            loaded: None,
            load: None,
            _workspace,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let repos = screen_repos(cx);
        let active: HashSet<&str> = repos.iter().map(|r| r.path.as_str()).collect();
        self.docs.retain(|p, _| active.contains(p.as_str()));
        let scope = Workspace::get(cx).scope().clone();
        for r in &repos {
            self.docs.entry(r.path.clone()).or_insert_with(|| {
                let repo = r.path.clone();
                let docs = resource::named_for_view(
                    cx,
                    scope.clone(),
                    format!("preview.docs:{repo}"),
                    Policy {
                        fresh_for: Some(Duration::ZERO),
                        poll: None,
                    },
                    vec![On::Status(repo.clone())],
                    move |scope, cx| scope.preview_docs(cx, repo.clone()),
                );
                Interest::view(docs, cx)
            });
        }
        cx.notify();
    }

    fn candidates(&self, cx: &App) -> Vec<(String, String, String)> {
        let repos = screen_repos(cx);
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for repo in &repos {
            if let Some(status) = Repo::get(cx, &repo.path).and_then(Repo::status) {
                for c in &status.changes {
                    if is_markdown(&c.path) && seen.insert((repo.path.clone(), c.path.clone())) {
                        out.push((repo.path.clone(), c.path.clone(), repo.name.clone()));
                    }
                }
            }
        }
        let docs = |repo: &RepoInfo| {
            self.docs
                .get(&repo.path)
                .and_then(|i| i.loaded(cx))
                .filter(|r| r.error.is_none())
                .and_then(|r| r.value.as_ref())
        };
        for repo in &repos {
            if let Some(docs) = docs(repo) {
                for path in &docs.paths {
                    if is_markdown(path) && seen.insert((repo.path.clone(), path.clone())) {
                        out.push((repo.path.clone(), path.clone(), repo.name.clone()));
                    }
                }
            }
        }
        if out.is_empty() {
            for repo in &repos {
                if docs(repo).is_some_and(|docs| docs.readme) {
                    out.push((repo.path.clone(), "README.md".into(), repo.name.clone()));
                }
            }
        }
        out
    }

    fn rows(&self, cx: &App) -> Vec<Row> {
        let candidates = self.candidates(cx);
        let multi = screen_repos(cx).len() > 1;
        let ql_items: Vec<_> = candidates
            .iter()
            .map(
                |(repo, path, repo_name)| crate::shell::popups::QuickLookItem::File {
                    repo: repo.clone(),
                    repo_name: repo_name.clone(),
                    path: path.clone(),
                    rev: None,
                    status: None,
                },
            )
            .collect();
        candidates
            .into_iter()
            .enumerate()
            .map(|(idx, (repo, path, repo_name))| {
                let (open_repo, open_path) = (repo.clone(), path.clone());
                let items = ql_items.clone();
                let mut row = Row::new(path.clone())
                    .id(format!("{repo}\0{path}"))
                    .search(format!("{repo_name} {path}"))
                    .open(move |window, cx| {
                        open_source(&open_repo, &open_path, window, cx);
                    })
                    .peek(move |window, cx| {
                        crate::shell::popups::open_quick_look(items.clone(), idx, None, window, cx);
                    });
                if multi {
                    row = row.detail(repo_name);
                }
                row
            })
            .collect()
    }

    fn select_row(&mut self, row_id: &str, cx: &mut Context<Self>) {
        let Some((repo, path)) = row_id.split_once('\0') else {
            return;
        };
        let key = (repo.to_owned(), path.to_owned());
        if self.selected.as_ref() == Some(&key)
            && (self.loaded.as_ref().map(|(k, _)| k) == Some(&key) || self.load.is_some())
        {
            return;
        }
        self.selected = Some(key.clone());
        self.loaded = None;
        let scope = Workspace::get(cx).scope().clone();
        let job = scope.read_file(
            cx,
            FileSource::Repo {
                repo: key.0.clone(),
                rev: None,
                path: key.1.clone(),
            },
            false,
        );
        self.load = Some(cx.spawn(async move |this, cx| {
            let result = job.await.map(|read| read.data);
            this.update(cx, |this, cx| {
                this.load = None;
                if this.selected.as_ref() == Some(&key) {
                    let built = match result {
                        Ok(FileData::Content(Content::Text { text })) => {
                            let links = Links::Repo {
                                repo: key.0.clone(),
                                rev: None,
                                path: key.1.clone(),
                            };
                            let opts = markdown_options_in(scope, links, MarkdownMode::File, false);
                            Ok(cx.new(|cx| Markdown::new(text, opts, cx)))
                        }
                        Ok(_) => Err("This file cannot be previewed as markdown.".into()),
                        Err(e) => Err(e.to_string()),
                    };
                    this.loaded = Some((key, built));
                    cx.notify();
                }
            })
            .ok();
        }));
    }
}

impl Render for PreviewState {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        match &self.loaded {
            Some((_, Ok(md))) => div()
                .id("room.preview.markdown")
                .test_support()
                .flex_1()
                .size_full()
                .min_h_0()
                .overflow_y_scroll()
                .child(md.clone())
                .into_any_element(),
            Some((_, Err(e))) => div()
                .p(space::XL)
                .text_size(text::small())
                .text_color(t.fail)
                .child(e.clone())
                .into_any_element(),
            None => ui::loading(cx).into_any_element(),
        }
    }
}

fn open_source(repo: &str, path: &str, window: &mut Window, cx: &mut App) {
    ui::overlay::close(window, cx);
    crate::files::open(
        cx,
        Location {
            repo: repo.to_owned(),
            path: path.to_owned(),
            rev: None,
            line: None,
            doc: None,
        },
    );
}

pub(crate) fn toggle_preview(window: &mut Window, cx: &mut App) {
    toggle_room(
        "room.preview",
        |cx| {
            let state = cx.new(PreviewState::new);
            let rows_state = state.clone();
            let detail_state = state.clone();
            Screen::new("room.preview", "Preview")
                .action("room.preview")
                .family(FAMILY)
                .empty("No markdown files found in this session.")
                .open_label("Open")
                .detail_fixed()
                .section("Docs", move |cx| rows_state.read(cx).rows(cx))
                .detail(move |row, _, cx| {
                    detail_state.update(cx, |s, cx| s.select_row(&row.id, cx));
                    detail_state.clone().into_any_element()
                })
                .open_tab_with("Open source", |_, row, window, cx| {
                    if let Some((repo, path)) = row.and_then(|r| r.id.split_once('\0')) {
                        open_source(repo, path, window, cx);
                    }
                })
                .watch(&state)
        },
        window,
        cx,
    );
}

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
                                            .tooltip(move |w, cx| {
                                                let tip = title_tip.clone();
                                                Tooltip::element(move |_, _| {
                                                    tip.clone().test_text(tip.clone())
                                                })
                                                .build(w, cx)
                                            })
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

struct CiState {
    pipelines: HashMap<String, (Interest<Vec<Pipeline>>, Subscription)>,
    default_branches: HashMap<String, (Interest<Option<String>>, Subscription)>,
    mrs: HashMap<String, (String, Interest<Option<MergeRequest>>, Subscription)>,
    mr_pipelines: HashMap<String, (u64, Interest<Vec<Pipeline>>, Subscription)>,
    jobs: HashMap<(String, u64), Interest<Vec<Stage>>>,
    collapsed: HashSet<String>,
    show_all: bool,
    _workspace: Subscription,
}

impl CiState {
    fn new(cx: &mut Context<Self>) -> Self {
        let _workspace = Workspace::observe(cx, |this: &mut Self, cx| this.sync(cx));
        let mut this = Self {
            pipelines: HashMap::new(),
            default_branches: HashMap::new(),
            mrs: HashMap::new(),
            mr_pipelines: HashMap::new(),
            jobs: HashMap::new(),
            collapsed: HashSet::new(),
            show_all: false,
            _workspace,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let repos = screen_repos(cx);
        let active: HashSet<&str> = repos.iter().map(|r| r.path.as_str()).collect();
        self.pipelines.retain(|p, _| active.contains(p.as_str()));
        self.default_branches
            .retain(|p, _| active.contains(p.as_str()));
        self.mrs.retain(|p, _| active.contains(p.as_str()));
        self.mr_pipelines.retain(|p, _| active.contains(p.as_str()));
        self.jobs.retain(|(p, _), _| active.contains(p.as_str()));
        let scope = Workspace::get(cx).scope().clone();
        for r in &repos {
            self.pipelines.entry(r.path.clone()).or_insert_with(|| {
                let res = kforge::pipelines(cx, scope.clone(), &r.path, None, true);
                let sub = cx.observe(&res, |this: &mut Self, _, cx| this.sync(cx));
                (Interest::shared_view(res, cx), sub)
            });
            self.default_branches
                .entry(r.path.clone())
                .or_insert_with(|| {
                    let res = kforge::default_branch(cx, scope.clone(), &r.path);
                    let sub = cx.observe(&res, |this: &mut Self, _, cx| this.sync(cx));
                    (Interest::shared_view(res, cx), sub)
                });
            let branch_key = Repo::get(cx, &r.path)
                .and_then(Repo::status)
                .and_then(|s| Some(format!("{}\0{}", s.branch.as_ref()?, s.upstream.as_ref()?)));
            match branch_key {
                Some(key) if self.mrs.get(&r.path).is_none_or(|(k, _, _)| k != &key) => {
                    let res = kforge::current_mr(cx, scope.clone(), &r.path, &key);
                    let sub = cx.observe(&res, |this: &mut Self, _, cx| this.sync(cx));
                    self.mrs
                        .insert(r.path.clone(), (key, Interest::shared_view(res, cx), sub));
                }
                None => {
                    self.mrs.remove(&r.path);
                }
                _ => {}
            }
            let mr_num = self.current_mr(&r.path, cx).map(|m| m.number);
            match mr_num {
                Some(num)
                    if self
                        .mr_pipelines
                        .get(&r.path)
                        .is_none_or(|(n, _, _)| *n != num) =>
                {
                    let res = kforge::pipelines(cx, scope.clone(), &r.path, Some(num), false);
                    let sub = cx.observe(&res, |this: &mut Self, _, cx| this.sync(cx));
                    self.mr_pipelines
                        .insert(r.path.clone(), (num, Interest::shared_view(res, cx), sub));
                }
                None => {
                    self.mr_pipelines.remove(&r.path);
                }
                _ => {}
            }
            let visible = self.visible_pipelines(&r.path, cx);
            for p in visible.iter().take(4) {
                self.jobs.entry((r.path.clone(), p.id)).or_insert_with(|| {
                    let res = kforge::jobs(cx, scope.clone(), &r.path, &p.project, p.id);
                    Interest::shared_view(res, cx)
                });
            }
        }
        cx.notify();
    }

    fn toggle_show_all(&mut self, cx: &mut Context<Self>) {
        self.show_all = !self.show_all;
        self.sync(cx);
    }

    fn toggle_repo(&mut self, repo: &str, cx: &mut Context<Self>) {
        if !self.collapsed.remove(repo) {
            self.collapsed.insert(repo.to_owned());
        }
        cx.notify();
    }

    fn ensure_jobs(&mut self, repo: &str, pipeline: &Pipeline, cx: &mut Context<Self>) {
        let key = (repo.to_owned(), pipeline.id);
        if self.jobs.contains_key(&key) {
            return;
        }
        let scope = Workspace::get(cx).scope().clone();
        let res = kforge::jobs(cx, scope, repo, &pipeline.project, pipeline.id);
        self.jobs.insert(key, Interest::shared_view(res, cx));
    }

    fn stages_for(&self, repo: &str, pipeline_id: u64, cx: &App) -> Vec<Stage> {
        self.jobs
            .get(&(repo.to_owned(), pipeline_id))
            .and_then(|i| i.loaded(cx))
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.clone())
            .unwrap_or_default()
    }

    fn default_branch<'a>(&self, repo: &str, cx: &'a App) -> Option<&'a str> {
        self.default_branches
            .get(repo)
            .and_then(|(i, _)| i.loaded(cx))
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.as_ref()?.as_deref())
    }

    fn current_mr<'a>(&self, repo: &str, cx: &'a App) -> Option<&'a MergeRequest> {
        self.mrs
            .get(repo)
            .and_then(|(_, i, _)| i.loaded(cx))
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.as_ref()?.as_ref())
            .filter(|m| m.state == MrState::Open)
    }

    fn all_pipelines<'a>(&self, repo: &str, cx: &'a App) -> &'a [Pipeline] {
        self.pipelines
            .get(repo)
            .and_then(|(i, _)| i.loaded(cx))
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.as_deref())
            .unwrap_or(&[])
    }

    fn mr_pipelines<'a>(&self, repo: &str, cx: &'a App) -> &'a [Pipeline] {
        self.mr_pipelines
            .get(repo)
            .and_then(|(_, i, _)| i.loaded(cx))
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.as_deref())
            .unwrap_or(&[])
    }

    fn visible_pipelines(&self, repo: &str, cx: &App) -> Vec<Pipeline> {
        let current_branch = Repo::get(cx, repo)
            .and_then(Repo::status)
            .and_then(|s| s.branch.as_deref());
        select_repo_pipelines(
            self.all_pipelines(repo, cx),
            self.mr_pipelines(repo, cx),
            self.default_branch(repo, cx),
            current_branch,
            self.current_mr(repo, cx),
            self.show_all,
        )
    }

    fn total_pipelines(&self, repo: &str, cx: &App) -> usize {
        select_repo_pipelines(
            self.all_pipelines(repo, cx),
            self.mr_pipelines(repo, cx),
            None,
            None,
            None,
            true,
        )
        .len()
    }

    fn rows(&self, state: &Entity<Self>, cx: &App) -> Vec<Row> {
        let repos = screen_repos(cx);
        let any_total = repos.iter().any(|r| self.total_pipelines(&r.path, cx) > 0);
        if !any_total {
            return Vec::new();
        }
        let mut rows = Vec::new();
        for repo in repos {
            let total = self.total_pipelines(&repo.path, cx);
            let pipes = self.visible_pipelines(&repo.path, cx);
            let expanded = !self.collapsed.contains(&repo.path);
            let count_meta = if !self.show_all && pipes.len() < total {
                format!("{} / {total}", pipes.len())
            } else {
                total.to_string()
            };
            let toggle_state = state.clone();
            let toggle_repo = repo.path.clone();
            let header_signal = pipes.first().map(|p| pipeline_signal(&p.status));
            let mut header = Row::new(repo.name.clone())
                .id(format!("repo\0{}", repo.path))
                .group(expanded)
                .meta(count_meta)
                .open(move |_, cx| {
                    toggle_state.update(cx, |s, cx| s.toggle_repo(&toggle_repo, cx));
                });
            if let Some(sig) = header_signal {
                header = header.signal(sig);
            }
            rows.push(header);
            if !expanded {
                continue;
            }
            for p in pipes {
                let stages = self.stages_for(&repo.path, p.id, cx);
                let primary_job = primary_job(&stages).cloned();
                let open_repo = repo.path.clone();
                let open_project = p.project.clone();
                let pid = p.id;
                let drill_stages = stages.clone();
                let drill_repo = repo.path.clone();
                let drill_project = p.project.clone();
                let mut row = Row::new(format!("#{} · {}", p.id, p.ref_))
                    .id(format!("pipeline\0{}\0{}", repo.path, p.id))
                    .detail(forge::name(&p.status))
                    .meta(p.source.clone())
                    .search(format!("{} {} {}", repo.name, p.ref_, p.id))
                    .signal(pipeline_signal(&p.status))
                    .open(move |window, cx| {
                        ui::overlay::close(window, cx);
                        if let Some(job) = &primary_job {
                            dock::open_doc(
                                Doc::Job {
                                    repo: open_repo.clone(),
                                    project: open_project.clone(),
                                    pipeline: Some(pid),
                                    id: job.id,
                                    name: job.name.clone(),
                                },
                                true,
                                window,
                                cx,
                            );
                        } else {
                            dock::open("pipelines", window, cx);
                        }
                    });
                if !drill_stages.is_empty() {
                    row = row.drill(move |_, _| {
                        jobs_drill_screen(
                            drill_repo.clone(),
                            drill_project.clone(),
                            pid,
                            drill_stages.clone(),
                        )
                    });
                }
                rows.push(row);
            }
        }
        rows
    }

    fn find_pipeline(&self, repo: &str, id: u64, cx: &App) -> Option<Pipeline> {
        self.all_pipelines(repo, cx)
            .iter()
            .chain(self.mr_pipelines(repo, cx))
            .find(|p| p.id == id)
            .cloned()
    }

    fn detail(&mut self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let mut parts = row.id.split('\0');
        match parts.next() {
            Some("repo") => {
                let Some(repo) = parts.next() else {
                    return div().into_any_element();
                };
                let repo_name = Workspace::get(cx).name_of(repo).to_string();
                let branch = Repo::get(cx, repo)
                    .and_then(Repo::status)
                    .and_then(|s| s.branch.clone());
                let default_branch = self.default_branch(repo, cx).map(str::to_owned);
                let shown = self.visible_pipelines(repo, cx).len();
                let total = self.total_pipelines(repo, cx);
                let show_all = self.show_all;
                let mut meta = Vec::new();
                if let Some(b) = branch {
                    meta.push(format!("branch {b}"));
                }
                if let Some(d) = default_branch {
                    meta.push(format!("default {d}"));
                }
                meta.push(if show_all || shown == total {
                    format!("{total} pipelines")
                } else {
                    format!("{shown} of {total} pipelines shown")
                });
                div()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(
                        div()
                            .text_size(text::title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(repo_name),
                    )
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(meta.join(" · ")),
                    )
                    .into_any_element()
            }
            Some("pipeline") => {
                let (Some(repo), Some(pid)) = (
                    parts.next(),
                    parts.next().and_then(|s| s.parse::<u64>().ok()),
                ) else {
                    return div().into_any_element();
                };
                let Some(p) = self.find_pipeline(repo, pid, cx) else {
                    return div()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(row.label.clone())
                        .into_any_element();
                };
                self.ensure_jobs(repo, &p, cx);
                let stages = self.stages_for(repo, pid, cx);
                let repo_name = Workspace::get(cx).name_of(repo).to_string();
                let short_sha = p.sha.get(..8).unwrap_or(&p.sha).to_string();
                let job_row = |stage_name: &str, inline_stage: bool, job: Job| {
                    let doc = Doc::Job {
                        repo: repo.to_owned(),
                        project: p.project.clone(),
                        pipeline: Some(pid),
                        id: job.id,
                        name: job.name.clone(),
                    };
                    let status = forge::name(&job.status);
                    let dur = forge::took(job.duration);
                    let tip = SharedString::from(if dur.is_empty() {
                        format!("{stage_name} / {} · {status}", job.name)
                    } else {
                        format!("{stage_name} / {} · {status} · {dur}", job.name)
                    });
                    let show_stage = inline_stage && !stage_name.eq_ignore_ascii_case(&job.name);
                    let show_status = job.status != PipelineStatus::Success;
                    let stage_label = stage_name.to_owned();
                    let status_color = if job.status == PipelineStatus::Failed {
                        t.fail
                    } else {
                        t.muted
                    };
                    ui::row(("room.ci.job", job.id), false, cx)
                        .test_support()
                        .role(Role::Button)
                        .aria_label(tip.clone())
                        .tooltip(move |w, cx| {
                            let tip = tip.clone();
                            Tooltip::element(move |_, _| tip.clone().test_text(tip.clone()))
                                .build(w, cx)
                        })
                        .h(room_size::row())
                        .gap(space::SM)
                        .on_hint_click(move |_, window, cx| {
                            ui::overlay::close(window, cx);
                            dock::open_doc(doc.clone(), true, window, cx);
                        })
                        .child(ui::signal_dot(pipeline_signal(&job.status), cx))
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(space::XS)
                                .overflow_hidden()
                                .when(show_stage, |d| {
                                    let prefix = SharedString::from(format!("{stage_label} /"));
                                    d.child(
                                        div()
                                            .flex_none()
                                            .text_size(text::small())
                                            .text_color(t.muted)
                                            .child(prefix.clone().test_text(prefix)),
                                    )
                                })
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(text::small())
                                        .text_color(t.fg)
                                        .child(job.name),
                                ),
                        )
                        .when(show_status, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .text_size(text::label())
                                    .text_color(status_color)
                                    .child(status.clone().test_text(status)),
                            )
                        })
                        .when(!dur.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .font_family(mono(cx))
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .child(dur),
                            )
                        })
                        .into_any_element()
                };
                let stage_els: Vec<AnyElement> = stages
                    .into_iter()
                    .map(|mut stage| {
                        if stage.jobs.len() == 1 {
                            let job = stage.jobs.remove(0);
                            return job_row(&stage.name, true, job);
                        }
                        let stage_name = stage.name;
                        let job_els: Vec<AnyElement> = stage
                            .jobs
                            .into_iter()
                            .map(|job| job_row(&stage_name, false, job))
                            .collect();
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::XXS)
                            .pt(space::XS)
                            .child({
                                let heading = SharedString::from(stage_name.to_uppercase());
                                div()
                                    .px(space::SM)
                                    .text_size(text::label())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.muted)
                                    .child(heading.clone().test_text(heading))
                            })
                            .children(job_els)
                            .into_any_element()
                    })
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .child(ui::signal_dot(pipeline_signal(&p.status), cx))
                            .child(
                                div()
                                    .text_size(text::title())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(format!("Pipeline #{}", p.id)),
                            ),
                    )
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(format!(
                                "{repo_name} · {} · {short_sha} · {}",
                                p.ref_,
                                forge::name(&p.status)
                            )),
                    )
                    .child(div().flex().flex_col().gap(space::XXS).children(stage_els))
                    .into_any_element()
            }
            _ => div().into_any_element(),
        }
    }
}

fn is_main_ref(ref_: &str, default_branch: Option<&str>) -> bool {
    matches!(ref_, "main" | "master" | "dev" | "develop")
        || default_branch.is_some_and(|d| ref_ == d)
}

fn is_current_mr_ref(ref_: &str, mr: Option<&MergeRequest>) -> bool {
    let Some(mr) = mr else {
        return false;
    };
    let n = mr.number;
    ref_ == format!("refs/merge-requests/{n}/head")
        || ref_ == format!("refs/merge-requests/{n}/merge")
        || ref_ == format!("refs/pull/{n}/head")
        || ref_ == format!("refs/pull/{n}/merge")
}

fn select_repo_pipelines(
    all: &[Pipeline],
    mr_only: &[Pipeline],
    default_branch: Option<&str>,
    current_branch: Option<&str>,
    current_mr: Option<&MergeRequest>,
    show_all: bool,
) -> Vec<Pipeline> {
    let mut merged: Vec<Pipeline> = Vec::with_capacity(all.len() + mr_only.len());
    let mut seen_ids = HashSet::new();
    let mut mr_ids = HashSet::new();
    for p in mr_only {
        let key = (p.project.host.clone(), p.project.path.clone(), p.id);
        mr_ids.insert(key.clone());
        if seen_ids.insert(key) {
            merged.push(p.clone());
        }
    }
    for p in all {
        let key = (p.project.host.clone(), p.project.path.clone(), p.id);
        if seen_ids.insert(key) {
            merged.push(p.clone());
        }
    }
    merged.sort_by_key(|p| std::cmp::Reverse((p.created, p.id)));
    if show_all {
        return merged;
    }
    let mut seen_refs: HashSet<(String, Option<u64>)> = HashSet::new();
    merged
        .into_iter()
        .filter(|p| {
            let key = (p.project.host.clone(), p.project.path.clone(), p.id);
            let allowed = is_main_ref(&p.ref_, default_branch)
                || current_branch.is_some_and(|b| p.ref_ == b)
                || is_current_mr_ref(&p.ref_, current_mr)
                || mr_ids.contains(&key);
            allowed && seen_refs.insert((p.ref_.clone(), p.workflow_id))
        })
        .collect()
}

fn jobs_drill_screen(
    repo: String,
    project: detached_core::types::Project,
    pipeline: u64,
    stages: Vec<Stage>,
) -> Screen {
    Screen::new("room.ci.jobs", format!("Pipeline #{pipeline} jobs"))
        .open_label("Open log")
        .section("Jobs", move |_| {
            let mut rows = Vec::new();
            for stage in &stages {
                for job in &stage.jobs {
                    let doc = Doc::Job {
                        repo: repo.clone(),
                        project: project.clone(),
                        pipeline: Some(pipeline),
                        id: job.id,
                        name: job.name.clone(),
                    };
                    rows.push(
                        Row::new(job.name.clone())
                            .id(job.id.to_string())
                            .detail(stage.name.clone())
                            .meta(forge::name(&job.status))
                            .signal(pipeline_signal(&job.status))
                            .open(move |window, cx| {
                                ui::overlay::close(window, cx);
                                dock::open_doc(doc.clone(), true, window, cx);
                            }),
                    );
                }
            }
            rows
        })
}

fn primary_job(stages: &[Stage]) -> Option<&Job> {
    stages
        .iter()
        .flat_map(|s| &s.jobs)
        .find(|j| j.status == PipelineStatus::Failed)
        .or_else(|| {
            stages
                .iter()
                .flat_map(|s| &s.jobs)
                .find(|j| matches!(j.status, PipelineStatus::Running | PipelineStatus::Pending))
        })
        .or_else(|| stages.iter().flat_map(|s| &s.jobs).next())
}

fn pipeline_signal(s: &PipelineStatus) -> Signal {
    match s {
        PipelineStatus::Success => Signal::Ready,
        PipelineStatus::Failed => Signal::Fail,
        PipelineStatus::Running | PipelineStatus::Pending => Signal::Pulse,
        _ => Signal::Neutral,
    }
}

pub(crate) fn toggle_ci(window: &mut Window, cx: &mut App) {
    toggle_room(
        "room.ci",
        |cx| {
            let state = cx.new(CiState::new);
            let rows_state = state.clone();
            let detail_state = state.clone();
            let header_state = state.clone();
            let key_state = state.clone();
            Screen::new("room.ci", "CI")
                .action("room.ci")
                .family(FAMILY)
                .empty("No pipelines.")
                .header_extra(move |refocus, _, cx| {
                    let show_all = header_state.read(cx).show_all;
                    let toggle = header_state.clone();
                    let refocus = refocus.clone();
                    let btn = if show_all {
                        ui::button("room.ci.showAll", "Show all pipelines", cx)
                    } else {
                        ui::quiet_button("room.ci.showAll", "Show all pipelines", cx)
                    };
                    btn.test_support()
                        .relative()
                        .role(Role::Button)
                        .aria_label("Show all pipelines")
                        .aria_selected(show_all)
                        .child(ui::anchor("room.ci.showAll"))
                        .on_hint_click(move |_, window, cx| {
                            toggle.update(cx, |s, cx| s.toggle_show_all(cx));
                            window.focus(&refocus, cx);
                        })
                        .into_any_element()
                })
                .section("Pipelines", move |cx| {
                    rows_state.read(cx).rows(&rows_state, cx)
                })
                .detail(move |row, _, cx| detail_state.update(cx, |s, cx| s.detail(row, cx)))
                .screen_key("a", "Show all pipelines", move |_, cx| {
                    key_state.update(cx, |s, cx| s.toggle_show_all(cx));
                })
                .open_tab("Open as tab", |window, cx| {
                    ui::overlay::close(window, cx);
                    dock::open("pipelines", window, cx);
                })
                .watch(&state)
        },
        window,
        cx,
    );
}

struct ProcessesState {
    defs: HashMap<String, Interest<Vec<ProcEntry>>>,
    ports: Option<(kernel::calls::ScopeId, Interest<Vec<Port>>)>,
    watched_log: Option<(EntityId, Subscription)>,
    _subs: [Subscription; 3],
}

impl ProcessesState {
    fn new(cx: &mut Context<Self>) -> Self {
        let forwards = crate::remote::ports::Forwards::global(cx);
        let _subs = [
            Workspace::observe(cx, |this: &mut Self, cx| this.sync(cx)),
            procs::observe_runs(cx),
            cx.observe(&forwards, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            defs: HashMap::new(),
            ports: None,
            watched_log: None,
            _subs,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let repos = screen_repos(cx);
        let active: HashSet<&str> = repos.iter().map(|r| r.path.as_str()).collect();
        self.defs.retain(|p, _| active.contains(p.as_str()));
        let scope = Workspace::get(cx).scope().clone();
        for r in &repos {
            self.defs.entry(r.path.clone()).or_insert_with(|| {
                Interest::view(procs::definitions_in(cx, scope.clone(), &r.path), cx)
            });
        }
        if self.ports.as_ref().map(|(id, _)| id) != Some(scope.id()) {
            let id = scope.id().clone();
            let interest = Interest::view(kports::listening(cx, scope), cx);
            self.ports = Some((id, interest));
        }
        cx.notify();
    }

    fn port_for(&self, repo: &str, name: &str, cx: &App) -> Option<Port> {
        let (_, interest) = self.ports.as_ref()?;
        let list = interest.loaded(cx)?.value.as_ref()?;
        list.iter()
            .find(|p| {
                matches!(
                    &p.owner,
                    PortOwner::Process { repo: r, name: n, .. } if r == repo && n == name
                )
            })
            .cloned()
    }

    fn port_column(&self, repo: &str, name: &str, cx: &App) -> Option<String> {
        let port = self.port_for(repo, name, cx)?;
        let machine = &Workspace::get(cx).scope().id().machine;
        match machine {
            Machine::Host(host_id) => {
                if let Some(fwd) = remote_ports::get(host_id, port.port, cx)
                    && matches!(fwd.state, ForwardState::Listening | ForwardState::Offline)
                {
                    Some(format!(":{} → :{}", port.port, fwd.local))
                } else {
                    Some(format!(":{}", port.port))
                }
            }
            Machine::Local => Some(format!(":{}", port.port)),
        }
    }

    fn process_rows(&self, cx: &App) -> Vec<Row> {
        let repos = screen_repos(cx);
        let multi = repos.len() > 1;
        room::session_processes(&repos, &self.defs, cx)
            .into_iter()
            .map(|p| {
                let (log_repo, log_name) = (p.repo.clone(), p.name.clone());
                let detail = if multi {
                    format!("{} · {}", p.repo_name, p.detail)
                } else {
                    p.detail
                };
                let port_col = self.port_column(&p.repo, &p.name, cx);
                let meta = match &port_col {
                    Some(col) => format!("{col} · {}", p.state_text),
                    None => p.state_text,
                };
                let mut search = format!("{} {}", p.repo_name, p.name);
                if let Some(col) = &port_col {
                    search.push(' ');
                    search.push_str(col);
                }
                Row::new(p.name.clone())
                    .id(format!("proc\0{}\0{}", p.repo, p.name))
                    .detail(detail)
                    .meta(meta)
                    .search(search)
                    .signal(p.signal)
                    .open(move |window, cx| {
                        ui::overlay::close(window, cx);
                        processes::show_run(log_repo.clone(), log_name.clone(), window, cx);
                    })
            })
            .collect()
    }

    fn file_rows(&self, cx: &App) -> Vec<Row> {
        let repos = screen_repos(cx);
        let multi = repos.len() > 1;
        let mut touched = Vec::new();
        for repo in &repos {
            if let Some(status) = Repo::get(cx, &repo.path).and_then(Repo::status) {
                for c in &status.changes {
                    touched.push((repo.path.clone(), repo.name.clone(), c.clone()));
                }
            }
        }
        let ql_items: Vec<_> = touched
            .iter()
            .map(
                |(repo, repo_name, c)| crate::shell::popups::QuickLookItem::File {
                    repo: repo.clone(),
                    repo_name: repo_name.clone(),
                    path: c.path.clone(),
                    rev: None,
                    status: Some(util::status_of(c)),
                },
            )
            .collect();
        touched
            .into_iter()
            .enumerate()
            .map(|(idx, (repo, repo_name, c))| {
                let st = util::status_of(&c);
                let (open_repo, open_path) = (repo.clone(), c.path.clone());
                let diff = DiffDoc {
                    repo: repo.clone(),
                    path: c.path.clone(),
                    orig_path: c.orig_path.clone(),
                    left: Side::Head,
                    right: Side::Worktree,
                };
                let items = ql_items.clone();
                let mut row = Row::new(c.path.clone())
                    .id(format!("file\0{repo}\0{}", c.path))
                    .meta(status_code(st))
                    .search(format!("{repo_name} {}", c.path))
                    .signal(status_signal(st))
                    .open(move |window, cx| {
                        open_source(&open_repo, &open_path, window, cx);
                    })
                    .peek(move |window, cx| {
                        crate::shell::popups::open_quick_look(items.clone(), idx, None, window, cx);
                    })
                    .menu(move |cx| crate::files::change_menu(diff.clone(), st, cx));
                if multi {
                    row = row.detail(repo_name);
                }
                row
            })
            .collect()
    }

    fn detail(&mut self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let mut parts = row.id.split('\0');
        match parts.next() {
            Some("proc") => {
                let (Some(repo), Some(name)) = (parts.next(), parts.next()) else {
                    self.watched_log = None;
                    return div().into_any_element();
                };
                let repos = screen_repos(cx);
                let found = room::session_processes(&repos, &self.defs, cx)
                    .into_iter()
                    .find(|p| p.repo == repo && p.name == name);
                let scope = Workspace::get(cx).scope().clone();
                let run = procs::get_in(cx, scope.id(), repo, name);
                match (&run, scope.id().is_local()) {
                    (Some(p), true)
                        if self.watched_log.as_ref().map(|(id, _)| *id) != Some(p.entity_id()) =>
                    {
                        self.watched_log =
                            Some((p.entity_id(), cx.observe(p, |_, _, cx| cx.notify())));
                    }
                    (None, _) | (_, false) => self.watched_log = None,
                    _ => {}
                }
                let running = run.as_ref().is_some_and(|p| p.read(cx).running());
                let log_lines: Vec<String> = run
                    .as_ref()
                    .map(|p| {
                        let log = &p.read(cx).log;
                        log.iter()
                            .skip(log.len().saturating_sub(24))
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                let (act_repo, act_name) = (repo.to_owned(), name.to_owned());
                let (log_repo, log_name) = (repo.to_owned(), name.to_owned());
                let (signal, state_text, detail_text, repo_name) = match found {
                    Some(p) => (p.signal, p.state_text, p.detail, p.repo_name),
                    None => (
                        Signal::Neutral,
                        "stopped".into(),
                        String::new(),
                        Workspace::get(cx).name_of(repo).to_string(),
                    ),
                };
                let port_info = self.port_for(repo, name, cx);
                let port_col = self.port_column(repo, name, cx);
                let port_button: Option<AnyElement> = port_info.as_ref().and_then(|p| {
                    let remote_port = p.port;
                    match &scope.id().machine {
                        Machine::Local => Some(
                            ui::quiet_button(
                                "room.proc.openPort",
                                format!("Open :{remote_port}"),
                                cx,
                            )
                            .test_support()
                            .aria_label(format!("Open :{remote_port}"))
                            .h(segment::height())
                            .on_hint_click(move |_, _, cx| {
                                cx.open_url(&format!("http://localhost:{remote_port}"));
                            })
                            .into_any_element(),
                        ),
                        Machine::Host(host_id) => match remote_ports::get(host_id, remote_port, cx)
                        {
                            Some(fwd) if fwd.state == ForwardState::Listening => {
                                let local = fwd.local;
                                Some(
                                    ui::quiet_button(
                                        "room.proc.openPort",
                                        format!("Open :{local}"),
                                        cx,
                                    )
                                    .test_support()
                                    .aria_label(format!("Open :{local}"))
                                    .h(segment::height())
                                    .on_hint_click(move |_, _, cx| {
                                        cx.open_url(&format!("http://localhost:{local}"));
                                    })
                                    .into_any_element(),
                                )
                            }
                            Some(fwd) if !matches!(fwd.state, ForwardState::Failed(_)) => None,
                            _ if p.forwardable => {
                                let host_id = host_id.clone();
                                Some(
                                    ui::quiet_button(
                                        "room.proc.forward",
                                        format!("Forward :{remote_port}"),
                                        cx,
                                    )
                                    .test_support()
                                    .aria_label(format!("Forward :{remote_port}"))
                                    .h(segment::height())
                                    .on_hint_click(move |_, _, cx| {
                                        remote_ports::start(
                                            host_id.clone(),
                                            remote_port,
                                            remote_port,
                                            false,
                                            cx,
                                        );
                                    })
                                    .into_any_element(),
                                )
                            }
                            _ => None,
                        },
                    }
                });
                let meta_line = match &port_col {
                    Some(col) => format!("{repo_name} · {state_text} · {col} · {detail_text}"),
                    None => format!("{repo_name} · {state_text} · {detail_text}"),
                };
                let name_tip = SharedString::from(name.to_owned());
                div()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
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
                                    .child(ui::signal_dot(signal, cx))
                                    .child(
                                        div()
                                            .id("room.proc.title")
                                            .test_support()
                                            .min_w_0()
                                            .truncate()
                                            .tooltip(move |w, cx| {
                                                let tip = name_tip.clone();
                                                Tooltip::element(move |_, _| {
                                                    tip.clone().test_text(tip.clone())
                                                })
                                                .build(w, cx)
                                            })
                                            .text_size(text::title())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.fg)
                                            .child(name.to_owned()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(space::XS)
                                    .child(if running {
                                        ui::quiet_button("room.proc.stop", "Stop", cx)
                                            .test_support()
                                            .h(segment::height())
                                            .on_hint_click(move |_, _, cx| {
                                                processes::control(
                                                    &scope,
                                                    act_repo.clone(),
                                                    act_name.clone(),
                                                    ProcOp::Stop,
                                                    cx,
                                                );
                                            })
                                            .into_any_element()
                                    } else {
                                        ui::primary_button("room.proc.start", "Start", cx)
                                            .test_support()
                                            .h(segment::height())
                                            .on_hint_click(move |_, _, cx| {
                                                processes::control(
                                                    &scope,
                                                    act_repo.clone(),
                                                    act_name.clone(),
                                                    ProcOp::Start,
                                                    cx,
                                                );
                                            })
                                            .into_any_element()
                                    })
                                    .children(port_button)
                                    .child(
                                        ui::quiet_button("room.proc.log", "Log", cx)
                                            .test_support()
                                            .h(segment::height())
                                            .on_hint_click(move |_, window, cx| {
                                                ui::overlay::close(window, cx);
                                                processes::show_run(
                                                    log_repo.clone(),
                                                    log_name.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(meta_line),
                    )
                    .when(!log_lines.is_empty(), |d| {
                        d.child(
                            ui::card_inset(div(), cx)
                                .p(space::SM)
                                .flex()
                                .flex_col()
                                .gap(space::XXS)
                                .font_family(mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .children(log_lines.into_iter().map(|line| div().child(line))),
                        )
                    })
                    .into_any_element()
            }
            Some("file") => {
                self.watched_log = None;
                let (Some(repo), Some(path)) = (parts.next(), parts.next()) else {
                    return div().into_any_element();
                };
                let (open_repo, open_path) = (repo.to_owned(), path.to_owned());
                let diff = DiffDoc {
                    repo: repo.to_owned(),
                    path: path.to_owned(),
                    orig_path: None,
                    left: Side::Head,
                    right: Side::Worktree,
                };
                let path_tip = SharedString::from(path.to_owned());
                div()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(space::SM)
                            .child(
                                div()
                                    .id("room.file.title")
                                    .test_support()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .tooltip(move |w, cx| {
                                        let tip = path_tip.clone();
                                        Tooltip::element(move |_, _| {
                                            tip.clone().test_text(tip.clone())
                                        })
                                        .build(w, cx)
                                    })
                                    .font_family(mono(cx))
                                    .text_size(text::title())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(path.to_owned()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(space::XS)
                                    .child(
                                        ui::primary_button("room.file.open", "Open file", cx)
                                            .test_support()
                                            .h(segment::height())
                                            .on_hint_click(move |_, window, cx| {
                                                open_source(&open_repo, &open_path, window, cx);
                                            }),
                                    )
                                    .child(
                                        ui::quiet_button("room.file.diff", "Show diff", cx)
                                            .test_support()
                                            .h(segment::height())
                                            .on_hint_click(move |_, window, cx| {
                                                ui::overlay::close(window, cx);
                                                show_diff(cx, diff.clone(), true);
                                            }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(Workspace::get(cx).name_of(repo).to_string()),
                    )
                    .into_any_element()
            }
            _ => {
                self.watched_log = None;
                div().into_any_element()
            }
        }
    }
}

fn parse_proc_id(id: &str) -> Option<(&str, &str)> {
    let mut parts = id.split('\0');
    (parts.next() == Some("proc"))
        .then(|| Some((parts.next()?, parts.next()?)))
        .flatten()
}

pub(crate) fn toggle_processes(window: &mut Window, cx: &mut App) {
    toggle_room(
        "room.processes",
        |cx| {
            let state = cx.new(ProcessesState::new);
            let proc_state = state.clone();
            let file_state = state.clone();
            let detail_state = state.clone();
            let port_state = state.clone();
            Screen::new("room.processes", "Processes & Files")
                .action("room.processes")
                .family(FAMILY)
                .empty("No processes or modified files in this session.")
                .section("Processes", move |cx| proc_state.read(cx).process_rows(cx))
                .section("Files", move |cx| file_state.read(cx).file_rows(cx))
                .detail(move |row, _, cx| detail_state.update(cx, |s, cx| s.detail(row, cx)))
                .section_key(0, "s", "Start / Stop", |row, _, cx| {
                    let Some((repo, name)) = parse_proc_id(&row.id) else {
                        return;
                    };
                    let scope = Workspace::get(cx).scope().clone();
                    let running = procs::get_in(cx, scope.id(), repo, name)
                        .is_some_and(|p| p.read(cx).running());
                    let op = if running { ProcOp::Stop } else { ProcOp::Start };
                    processes::control(&scope, repo.to_owned(), name.to_owned(), op, cx);
                })
                .section_key(0, "p", "Forward port", move |row, _, cx| {
                    let Some((repo, name)) = parse_proc_id(&row.id) else {
                        return;
                    };
                    let Some(port) = port_state.read(cx).port_for(repo, name, cx) else {
                        return;
                    };
                    match &Workspace::get(cx).scope().id().machine {
                        Machine::Local => cx.open_url(&format!("http://localhost:{}", port.port)),
                        Machine::Host(host_id) => match remote_ports::get(host_id, port.port, cx) {
                            Some(fwd) if fwd.state == ForwardState::Listening => {
                                cx.open_url(&format!("http://localhost:{}", fwd.local));
                            }
                            Some(fwd) if !matches!(fwd.state, ForwardState::Failed(_)) => {}
                            _ if port.forwardable => {
                                remote_ports::start(
                                    host_id.clone(),
                                    port.port,
                                    port.port,
                                    false,
                                    cx,
                                );
                            }
                            _ => {}
                        },
                    }
                })
                .section_key(0, "l", "Log", |row, window, cx| {
                    let Some((repo, name)) = parse_proc_id(&row.id) else {
                        return;
                    };
                    ui::overlay::close(window, cx);
                    processes::show_run(repo.to_owned(), name.to_owned(), window, cx);
                })
                .open_tab_with("Open as tab", |_, row, window, cx| {
                    ui::overlay::close(window, cx);
                    if let Some((repo, _)) = row.and_then(|r| parse_proc_id(&r.id)) {
                        dock::open_doc(
                            Doc::Process {
                                repo: repo.to_owned(),
                            },
                            true,
                            window,
                            cx,
                        );
                    } else {
                        dock::open("processes", window, cx);
                    }
                })
                .watch(&state)
        },
        window,
        cx,
    );
}

/// Renders a room-header count chip whose tooltip carries its chord.
pub(super) fn count_chip(
    id: &'static str,
    action: &'static str,
    label: String,
    signal: Option<Signal>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let desc = crate::keymap::chord_for(action, cx);
    ui::titled_action(
        ui::quiet_button(id, "", cx)
            .h(room_size::chip())
            .px(space::SM)
            .rounded(radius::ITEM)
            .gap(space::XS)
            .children(signal.map(|s| ui::signal_dot(s, cx)))
            .child(
                div()
                    .text_size(text::label())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.fg)
                    .child(label.clone()),
            ),
        label,
        action,
    )
    .when(!desc.is_empty(), |d| d.aria_description(desc))
    .test_support()
    .on_hint_click(move |_, w, cx| crate::actions::dispatch(w, cx, action))
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use detached_core::types::{
        MergeRequest, MrState, Pipeline, PipelineStatus, Project, Provider,
    };

    use super::select_repo_pipelines;

    fn pipe(id: u64, ref_: &str, created: i64, workflow_id: Option<u64>) -> Pipeline {
        Pipeline {
            id,
            workflow_id,
            project: Project {
                host: "forge.example".into(),
                path: "group/app".into(),
            },
            status: PipelineStatus::Success,
            ref_: ref_.into(),
            sha: "abc12345".into(),
            source: "push".into(),
            created,
            started: None,
            finished: None,
            web_url: String::new(),
            cancellable: false,
            retryable: false,
        }
    }

    fn open_mr(number: u64) -> MergeRequest {
        let project = Project {
            host: "forge.example".into(),
            path: "group/app".into(),
        };
        MergeRequest {
            provider: Provider::Gitlab,
            number,
            title: "MR".into(),
            description: String::new(),
            state: MrState::Open,
            draft: false,
            author: "dev".into(),
            source_project: project.clone(),
            source_branch: "feat".into(),
            target_project: project,
            target_branch: "main".into(),
            base_sha: String::new(),
            start_sha: String::new(),
            head_sha: String::new(),
            labels: vec![],
            reviewers: vec![],
            approved_by: vec![],
            approved: false,
            approvals_required: None,
            has_conflicts: false,
            blocking: None,
            merge_methods: vec![],
            can_delete_source_branch: false,
            auto_merge: false,
            pipeline: None,
            web_url: String::new(),
            project_url: String::new(),
            updated: 0,
        }
    }

    #[test]
    fn select_repo_pipelines_keeps_main_current_and_mr_newest_per_ref_until_show_all() {
        let all = vec![
            pipe(1, "main", 10, None),
            pipe(2, "main", 20, None),
            pipe(3, "dev", 15, None),
            pipe(4, "trunk", 18, None),
            pipe(5, "feat", 12, None),
            pipe(6, "refs/merge-requests/40/head", 25, None),
            pipe(7, "refs/merge-requests/99/head", 30, None),
            pipe(8, "other-branch", 28, None),
        ];
        let mr = open_mr(40);
        let filtered: Vec<u64> =
            select_repo_pipelines(&all, &[], Some("trunk"), Some("feat"), Some(&mr), false)
                .into_iter()
                .map(|p| p.id)
                .collect();
        assert_eq!(filtered, vec![6, 2, 4, 3, 5]);

        let shown_all: Vec<u64> =
            select_repo_pipelines(&all, &[], Some("trunk"), Some("feat"), Some(&mr), true)
                .into_iter()
                .map(|p| p.id)
                .collect();
        assert_eq!(shown_all, vec![7, 8, 6, 2, 4, 3, 5, 1]);
    }
}
