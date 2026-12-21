use std::collections::{HashMap, HashSet};
use std::time::Duration;

use detached_core::types::{Content, RepoInfo};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
};
use kernel::calls::{FileData, FileSource, PreviewDocs};
use kernel::repo::Repo;
use kernel::resource::{self, Interest, On, Policy};
use kernel::workspace::Workspace;

use super::{FAMILY, QuickLookItem, open_quick_look, open_source, screen_repos, toggle_room};
use crate::files::{Links, markdown_options_in};
use render::{Markdown, MarkdownMode, is_markdown};
use ui::{self, Row, Screen, space, text, theme};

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
            .map(|(repo, path, repo_name)| QuickLookItem::File {
                repo: repo.clone(),
                repo_name: repo_name.clone(),
                path: path.clone(),
                rev: None,
                status: None,
            })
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
                        open_quick_look(items.clone(), idx, None, window, cx);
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
