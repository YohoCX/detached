//! What needs a look, over the log of the Events page.

mod found;

use std::collections::HashMap;

use detached_core::error::Result;
use detached_core::types::{Job, Pipeline, PipelineStatus};
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, AsyncApp, Context, Div, IntoElement, ParentElement,
    Render, Styled, Task, Window,
};
use kernel::calls::Scope;
use kernel::doc::Doc;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::basis::{Icon, column, row, tiny};
use kit::controls::{button, dot, icon_button};
use kit::patterns::{ListRow, list_row};
use kit::tokens::{space, width};

use super::{data::workspace_repos, enter_session};
use crate::events::{Above, opened, rows_with};
use crate::{chat, council, dock, pages, util};
use found::{Failure, Findings, Kind, News, in_short, news};

pub(super) fn page(_: &pages::Page, _: &mut Window, cx: &mut App) -> AnyView {
    let view = cx.new(|_| Needs::default()).into();
    crate::events::page_with(
        Above {
            view,
            any: |cx| !news(cx).is_empty(),
        },
        cx,
    )
}

enum Log {
    Loading,
    Read { job: Option<Job>, text: String },
    Failed(String),
}

/// A failure that is open in the list.
struct Open {
    id: String,
    log: Log,
    whole: bool,
    _load: Task<()>,
}

#[derive(Default)]
struct Needs {
    pipelines: HashMap<String, Interest<Vec<Pipeline>>>,
    open: Option<Open>,
}

async fn read_log(scope: Scope, of: Failure, cx: &mut AsyncApp) -> Result<(Option<Job>, String)> {
    let (repo, project) = (of.repo, of.pipeline.project);
    let jobs =
        |cx: &mut App| scope.pipeline_jobs(cx, repo.clone(), project.clone(), of.pipeline.id);
    let stages = cx.update(jobs).await?;
    let mut jobs = stages.into_iter().flat_map(|s| s.jobs);
    let Some(job) = jobs.find(|j| j.status == PipelineStatus::Failed) else {
        return Ok((None, String::new()));
    };
    let (mut text, mut from) = (String::new(), 0);
    loop {
        let part = |cx: &mut App| scope.job_log(cx, repo.clone(), project.clone(), job.id, from);
        let part = cx.update(part).await?;
        text.push_str(&part.text);
        if !part.more {
            return Ok((Some(job), text));
        }
        from = part.next;
    }
}

impl Needs {
    /// Loads the pipelines of what is checked out, as long as the page is there.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().clone();
        let mut repos: Vec<_> = workspace_repos(cx).into_iter().map(|r| r.0).collect();
        repos.retain(|path| {
            let status = Repo::get(cx, path).and_then(Repo::status);
            status.is_some_and(|s| s.upstream.is_some())
        });
        self.pipelines.retain(|path, _| repos.contains(path));
        for path in repos {
            self.pipelines.entry(path).or_insert_with_key(|path| {
                let list = kernel::forge::pipelines(cx, scope.clone(), path, None, false);
                Interest::shared_view(list, cx)
            });
        }
    }

    fn toggle(&mut self, id: String, of: Failure, cx: &mut Context<Self>) {
        cx.notify();
        if self.open.take_if(|open| open.id == id).is_some() {
            return;
        }
        let scope = Workspace::get(cx).scope().clone();
        let _load = cx.spawn(async move |this, cx| {
            let read = read_log(scope, of, cx).await;
            let log = match read {
                Ok((job, text)) => Log::Read { job, text },
                Err(e) => Log::Failed(e.to_string()),
            };
            this.update(cx, |this, cx| {
                if let Some(open) = &mut this.open {
                    open.log = log;
                }
                cx.notify();
            })
            .ok();
        });
        self.open = Some(Open {
            id,
            log: Log::Loading,
            whole: false,
            _load,
        });
    }

    fn row(&self, ix: usize, of: &News, cx: &Context<Self>) -> ListRow {
        let (tone, why) = of.tone();
        let place = of.place.clone().map(|place| {
            let place = tiny(place).dim();
            row().min_w_0().max_w(width::letters(12)).child(place)
        });
        let age = tiny(util::age(util::now() - of.at)).dim();
        let end = row().flex_none().gap(space::SM).children(place).child(age);
        let gone = of.id.clone();
        let dismiss = icon_button(("news.dismiss", ix), Icon::Close, "Dismiss");
        let (this, id, kind) = (cx.weak_entity(), of.id.clone(), of.kind.clone());
        list_row(("news.row", ix), of.label.clone())
            .leading(dot(tone, why))
            .trailing(end)
            .picked(self.open.as_ref().is_some_and(|open| open.id == of.id))
            .action(dismiss.on_click(move |_, window, cx| {
                found::dismiss(gone.clone(), cx);
                window.refresh();
            }))
            .on_click(move |_, window, cx| match &kind {
                Kind::Council(of) => show_findings(of, window, cx),
                Kind::Pipeline(of) => {
                    let (id, of) = (id.clone(), (**of).clone());
                    this.update(cx, |this, cx| this.toggle(id, of, cx)).ok();
                }
            })
    }

    fn opened(&self, ix: usize, of: &Failure, open: &Open, cx: &Context<Self>) -> AnyElement {
        let (job, text) = match &open.log {
            Log::Loading => (None, "Loading the log…".to_owned()),
            Log::Failed(e) => (None, e.clone()),
            Log::Read { job, text } if text.trim().is_empty() => {
                (job.as_ref(), "The failure left no log.".to_owned())
            }
            Log::Read { job, text } if open.whole => (job.as_ref(), text.clone()),
            Log::Read { job, text } => (job.as_ref(), in_short(text)),
        };
        let place = [Some(&of.place), job.map(|j| &j.name)];
        let place = place.into_iter().flatten().cloned().collect::<Vec<_>>();
        let foot = column()
            .gap(space::SM)
            .child(tiny(place.join(" · ")).dim())
            .child(self.actions(of, open, job, &text, cx));
        opened("news", ix, text, Some(foot.into_any_element()), cx)
    }

    fn actions(
        &self,
        of: &Failure,
        open: &Open,
        job: Option<&Job>,
        text: &str,
        cx: &Context<Self>,
    ) -> Div {
        let word = if open.whole { "In short" } else { "Whole log" };
        let whole = button("news.whole", word)
            .quiet()
            .disabled(!matches!(open.log, Log::Read { .. }))
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(open) = &mut this.open {
                    open.whole = !open.whole;
                }
                cx.notify();
            }));
        let url = job.map(|j| &j.web_url).filter(|url| !url.is_empty());
        let url = url.unwrap_or(&of.pipeline.web_url).clone();
        let browser = (!url.is_empty()).then(|| {
            button("news.browser", "Open in browser")
                .quiet()
                .on_click(move |_, _, cx| util::open_link(&url, cx))
        });
        let doc = job.map(|job| Doc::Job {
            repo: of.repo.clone(),
            project: of.pipeline.project.clone(),
            pipeline: Some(of.pipeline.id),
            id: job.id,
            name: job.name.clone(),
        });
        let tab = doc.map(|doc| {
            button("news.job", "Open the job")
                .quiet()
                .on_click(move |_, window, cx| {
                    enter_session(window, cx);
                    dock::open_doc(doc.clone(), true, window, cx);
                })
        });
        let prompt = format!(
            "Investigate CI failure in pipeline #{} on {}:\n```\n{text}\n```",
            of.pipeline.id, of.pipeline.ref_
        );
        let repo = of.repo.clone();
        let connected = Workspace::get(cx).scope().is_connected();
        let send = button("news.send", "Send to chat")
            .disabled(!connected || matches!(open.log, Log::Loading))
            .on_click(move |_, window, cx| {
                enter_session(window, cx);
                chat::ask(repo.clone(), prompt.clone(), cx);
            });
        row()
            .flex_wrap()
            .gap(space::SM)
            .child(send)
            .child(whole)
            .children(tab)
            .children(browser)
    }
}

fn show_findings(of: &Findings, window: &mut Window, cx: &mut App) {
    enter_session(window, cx);
    kernel::ui_state::set("council.mode", 2usize, cx);
    council::show_finding(&of.repo, &of.task, &of.round, of.first.as_deref(), cx);
}

impl Render for Needs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow(cx);
        let news = news(cx);
        let rows = news.iter().enumerate();
        let rows: Vec<_> = rows.map(|(ix, of)| self.row(ix, of, cx)).collect();
        let open = self.open.as_ref().and_then(|open| {
            let ix = news.iter().position(|of| of.id == open.id)?;
            match &news[ix].kind {
                Kind::Pipeline(of) => Some((ix, self.opened(ix, of, open, cx))),
                Kind::Council(_) => None,
            }
        });
        column()
            .w_full()
            .children((!rows.is_empty()).then(|| rows_with("news", "Needs a look", rows, open)))
    }
}
