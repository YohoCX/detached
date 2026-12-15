//! Room popup screens: Changes (Mod+3), Preview (Mod+4), Council & CI (Mod+5) and
//! Processes & Files (Mod+6). Their state lives in entities created on open and dropped on close.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use detached_core::council::track::Fate;
use detached_core::host::Op as ProcOp;
use detached_core::processes::Entry as ProcEntry;
use detached_core::sessions::MAIN;
use detached_core::types::{Content, Job, Pipeline, PipelineStatus, RepoInfo, Side, Stage};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder,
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

struct ChecksState {
    rounds: HashMap<String, Interest<council::Rounds>>,
    pipelines: HashMap<String, (Interest<Vec<Pipeline>>, Subscription)>,
    jobs: HashMap<(String, u64), Interest<Vec<Stage>>>,
    _subs: [Subscription; 2],
}

impl ChecksState {
    fn new(cx: &mut Context<Self>) -> Self {
        let _subs = [
            Workspace::observe(cx, |this: &mut Self, cx| this.sync(cx)),
            live::observe_runs(cx),
        ];
        let mut this = Self {
            rounds: HashMap::new(),
            pipelines: HashMap::new(),
            jobs: HashMap::new(),
            _subs,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let repos = screen_repos(cx);
        let active: HashSet<&str> = repos.iter().map(|r| r.path.as_str()).collect();
        self.rounds.retain(|p, _| active.contains(p.as_str()));
        self.pipelines.retain(|p, _| active.contains(p.as_str()));
        let scope = Workspace::get(cx).scope().clone();
        let mut wanted_jobs = HashSet::new();
        for r in &repos {
            self.rounds
                .entry(r.path.clone())
                .or_insert_with(|| Interest::shared_view(council::rounds(cx, &r.path), cx));
            let (list, _) = self.pipelines.entry(r.path.clone()).or_insert_with(|| {
                let res = kforge::pipelines(cx, scope.clone(), &r.path, None, false);
                let sub = cx.observe(&res, |this: &mut Self, _, cx| this.sync(cx));
                (Interest::shared_view(res, cx), sub)
            });
            let top: Vec<_> = list
                .loaded(cx)
                .filter(|res| res.error.is_none())
                .and_then(|res| res.value.as_ref())
                .map(|pipes| {
                    pipes
                        .iter()
                        .take(4)
                        .map(|p| (p.id, p.project.clone()))
                        .collect()
                })
                .unwrap_or_default();
            for (pid, project) in top {
                wanted_jobs.insert((r.path.clone(), pid));
                self.jobs.entry((r.path.clone(), pid)).or_insert_with(|| {
                    let res = kforge::jobs(cx, scope.clone(), &r.path, &project, pid);
                    Interest::shared_view(res, cx)
                });
            }
        }
        self.jobs.retain(|k, _| wanted_jobs.contains(k));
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

    fn council_rows(&self, cx: &App) -> Vec<Row> {
        let repos = screen_repos(cx);
        let multi = repos.len() > 1;
        let mut rows = Vec::new();
        for run in live::all(cx) {
            let c = run.read(cx);
            if !repos.iter().any(|r| r.path == c.repo)
                || !matches!(c.phase, live::Phase::Preparing | live::Phase::Running)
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

    fn stages_for(&self, repo: &str, pipeline_id: u64, cx: &App) -> Vec<Stage> {
        self.jobs
            .get(&(repo.to_owned(), pipeline_id))
            .and_then(|i| i.loaded(cx))
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.clone())
            .unwrap_or_default()
    }

    fn ci_rows(&self, cx: &App) -> Vec<Row> {
        let repos = screen_repos(cx);
        let multi = repos.len() > 1;
        let mut all: Vec<(RepoInfo, Pipeline)> = Vec::new();
        for repo in &repos {
            let Some(pipes) = self
                .pipelines
                .get(&repo.path)
                .and_then(|(i, _)| i.loaded(cx))
                .filter(|r| r.error.is_none())
                .and_then(|r| r.value.as_ref())
            else {
                continue;
            };
            for p in pipes {
                all.push((repo.clone(), p.clone()));
            }
        }
        all.sort_by_key(|(_, p)| std::cmp::Reverse((p.created, p.id)));
        all.into_iter()
            .map(|(repo, p)| {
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
                    .detail(if multi {
                        format!("{} · {}", repo.name, forge::name(&p.status))
                    } else {
                        forge::name(&p.status)
                    })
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
                row
            })
            .collect()
    }

    fn find_pipeline(&self, repo: &str, id: u64, cx: &App) -> Option<Pipeline> {
        self.pipelines
            .get(repo)?
            .0
            .loaded(cx)?
            .value
            .as_ref()?
            .iter()
            .find(|p| p.id == id)
            .cloned()
    }

    fn detail(&mut self, row: &Row, cx: &mut Context<Self>) -> AnyElement {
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
                div()
                    .flex()
                    .flex_col()
                    .gap(space::MD)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .child(ui::signal_dot(Signal::Pulse, cx))
                            .child(
                                div()
                                    .text_size(text::title())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(title),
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
                    .child(
                        div().child(
                            ui::primary_button("room.checks.openLive", "Open run", cx)
                                .test_support()
                                .on_hint_click(move |_, window, cx| {
                                    ui::overlay::close(window, cx);
                                    dock::open_doc(doc.clone(), true, window, cx);
                                }),
                        ),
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
                    .gap(space::MD)
                    .child(
                        div()
                            .text_size(text::title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(row.label.clone()),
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
                                    .p(space::MD)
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
                                    .p(space::MD)
                                    .font_family(mono(cx))
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child(fix),
                            )
                        })
                    })
                    .child(
                        div().child(
                            ui::primary_button("room.checks.openFinding", "Inspect finding", cx)
                                .test_support()
                                .on_hint_click(move |_, window, cx| {
                                    ui::overlay::close(window, cx);
                                    app_council::show_finding(
                                        &r_repo,
                                        &r_task,
                                        &r_round,
                                        Some(&r_id),
                                        cx,
                                    );
                                }),
                        ),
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
                let stage_els: Vec<AnyElement> = stages
                    .into_iter()
                    .map(|stage| {
                        let job_els: Vec<AnyElement> = stage
                            .jobs
                            .into_iter()
                            .map(|job| {
                                let doc = Doc::Job {
                                    repo: repo.to_owned(),
                                    project: p.project.clone(),
                                    pipeline: Some(pid),
                                    id: job.id,
                                    name: job.name.clone(),
                                };
                                ui::card_button(("room.checks.job", job.id), cx)
                                    .test_support()
                                    .w_full()
                                    .gap(space::SM)
                                    .px(space::MD)
                                    .py(space::XS)
                                    .on_hint_click(move |_, window, cx| {
                                        ui::overlay::close(window, cx);
                                        dock::open_doc(doc.clone(), true, window, cx);
                                    })
                                    .child(ui::signal_dot(pipeline_signal(&job.status), cx))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(text::small())
                                            .text_color(t.fg)
                                            .child(job.name),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_size(text::label())
                                            .text_color(t.muted)
                                            .child(forge::name(&job.status)),
                                    )
                                    .into_any_element()
                            })
                            .collect();
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::XS)
                            .child(
                                div()
                                    .text_size(text::label())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.muted)
                                    .child(stage.name.to_uppercase()),
                            )
                            .children(job_els)
                            .into_any_element()
                    })
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(space::MD)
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
                    .children(stage_els)
                    .into_any_element()
            }
            _ => div().into_any_element(),
        }
    }
}

fn jobs_drill_screen(
    repo: String,
    project: detached_core::types::Project,
    pipeline: u64,
    stages: Vec<Stage>,
) -> Screen {
    Screen::new("room.checks.jobs", format!("Pipeline #{pipeline} jobs"))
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

pub(crate) fn toggle_checks(window: &mut Window, cx: &mut App) {
    toggle_room(
        "room.checks",
        |cx| {
            let state = cx.new(ChecksState::new);
            let council_state = state.clone();
            let ci_state = state.clone();
            let detail_state = state.clone();
            Screen::new("room.checks", "Council & CI")
                .action("room.checks")
                .family(FAMILY)
                .empty("No open findings or pipelines.")
                .section("Council", move |cx| council_state.read(cx).council_rows(cx))
                .section("CI", move |cx| ci_state.read(cx).ci_rows(cx))
                .detail(move |row, _, cx| detail_state.update(cx, |s, cx| s.detail(row, cx)))
                .screen_key("r", "Run Council", |window, cx| {
                    ui::overlay::close(window, cx);
                    dock::open("council", window, cx);
                })
                .open_tab_with("Open as tab", |section, _, window, cx| {
                    ui::overlay::close(window, cx);
                    dock::open(
                        if section == 0 { "council" } else { "pipelines" },
                        window,
                        cx,
                    );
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

    fn detail(&self, row: &Row, cx: &App) -> AnyElement {
        let t = theme(cx);
        let mut parts = row.id.split('\0');
        match parts.next() {
            Some("proc") => {
                let (Some(repo), Some(name)) = (parts.next(), parts.next()) else {
                    return div().into_any_element();
                };
                let repos = screen_repos(cx);
                let found = room::session_processes(&repos, &self.defs, cx)
                    .into_iter()
                    .find(|p| p.repo == repo && p.name == name);
                let scope = Workspace::get(cx).scope().clone();
                let run = procs::get_in(cx, scope.id(), repo, name);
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
                let tab_repo = repo.to_owned();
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
                div()
                    .flex()
                    .flex_col()
                    .gap(space::MD)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .child(ui::signal_dot(signal, cx))
                            .child(
                                div()
                                    .text_size(text::title())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(name.to_owned()),
                            ),
                    )
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(meta_line),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(space::SM)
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
                            )
                            .child(
                                ui::quiet_button("room.processes.manage", "Open Processes…", cx)
                                    .test_support()
                                    .h(segment::height())
                                    .on_hint_click(move |_, window, cx| {
                                        ui::overlay::close(window, cx);
                                        dock::open_doc(
                                            Doc::Process {
                                                repo: tab_repo.clone(),
                                            },
                                            true,
                                            window,
                                            cx,
                                        );
                                    }),
                            ),
                    )
                    .when(!log_lines.is_empty(), |d| {
                        d.child(
                            ui::card_inset(div(), cx)
                                .p(space::MD)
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
                div()
                    .flex()
                    .flex_col()
                    .gap(space::MD)
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(path.to_owned()),
                    )
                    .child(
                        div()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(Workspace::get(cx).name_of(repo).to_string()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(space::SM)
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
                    )
                    .into_any_element()
            }
            _ => div().into_any_element(),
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
                .detail(move |row, _, cx| detail_state.read(cx).detail(row, cx))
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

/// Renders one of the four room-header count chips that open a room screen and show its chord.
pub(super) fn count_chip(
    id: &'static str,
    action: &'static str,
    label: String,
    signal: Option<Signal>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let chord = crate::keymap::chord_for(action, cx);
    let desc = chord.clone();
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
            )
            .when(!chord.is_empty(), |d| d.child(ui::kbd(chord, cx))),
        label,
        action,
    )
    .when(!desc.is_empty(), |d| d.aria_description(desc))
    .test_support()
    .on_hint_click(move |_, w, cx| crate::actions::dispatch(w, cx, action))
    .into_any_element()
}
