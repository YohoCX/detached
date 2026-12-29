//! Background loads for Search Everywhere merge requests and saved chat words.

use std::collections::HashSet;
use std::time::Duration;

use detached_core::types::{MrFilter, RepoInfo};
use gpui_kit::{App, Context};
use kernel::resource::Interest;
use kernel::workspace::Workspace;

use super::items::{FEW, mr_number};
use super::{ChatSearch, Item, Mode, Palette, Row, hits};

impl Palette {
    pub(super) fn watch_mrs(&mut self, cx: &mut Context<Self>) {
        if self.mode != Some(Mode::Everywhere) {
            self.mrs.clear();
            return;
        }
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let repos: Vec<String> = w.session_repos().iter().map(|r| r.path.clone()).collect();
        self.mrs.retain(|r, _| repos.contains(r));
        for repo in repos {
            self.mrs.entry(repo).or_insert_with_key(|repo| {
                let mrs = kernel::forge::mrs(cx, scope.clone(), repo, MrFilter::Open);
                Interest::shared_view(mrs, cx)
            });
        }
    }

    pub(super) fn search_chats(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let query = self.input.read(cx).value().trim().to_owned();
        if self.mode != Some(Mode::Session)
            || w.id().is_none()
            || query.is_empty()
            || mr_number(&query).is_some()
        {
            self.chats = None;
            return;
        }
        if self.chats.as_ref().is_some_and(|s| s.query == query) {
            return;
        }
        let scope = w.scope().clone();
        let mut folders: Vec<String> = w.repos().iter().map(|r| r.path.clone()).collect();
        folders.extend(
            w.sessions()
                .iter()
                .filter(|s| s.visible())
                .flat_map(|s| &s.members)
                .map(|m| m.path.clone()),
        );
        if let Some(ws) = kernel::settings::Settings::in_scope(cx, scope.id())
            .and_then(|s| s.workspaces.iter().find(|w| w.id == scope.id().workspace))
        {
            folders.extend_from_slice(&ws.folders);
        }
        let asked = query.clone();
        self.chats = Some(ChatSearch {
            query,
            matches: None,
            older: false,
            _load: cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let task = cx.update(|cx| scope.search_chats(cx, asked.clone(), folders));
                let found = task.await;
                _ = this.update(cx, |this, cx| {
                    if this.scope == *scope.id()
                        && let Some(search) = &mut this.chats
                        && search.query == asked
                    {
                        match found {
                            Ok(ids) => search.matches = Some(ids.into_iter().collect()),
                            Err(e) if e.to_string() == kernel::calls::OLDER => {
                                search.older = true;
                                search.matches = Some(HashSet::new());
                            }
                            Err(_) => search.matches = Some(HashSet::new()),
                        }
                        cx.notify();
                    }
                });
            }),
        });
    }

    pub(super) fn merge_requests(&self, query: &str, cx: &App) -> Vec<Row> {
        let w = Workspace::get(cx);
        let of_repo = |repo: &RepoInfo| {
            let repo = repo.path.clone();
            kernel::forge::loaded_mrs(cx, w.scope().id(), &repo)
                .into_iter()
                .map(move |mr| Item::Mr {
                    title: format!("{} {}", kernel::forge::number(&mr), mr.title),
                    repo: repo.clone(),
                    number: mr.number,
                })
        };
        let items: Vec<_> = w.session_repos().iter().flat_map(of_repo).collect();
        let mut rows: Vec<_> = hits(&items, query).into_iter().take(FEW).collect();
        let (mut loading, mut errors) = (false, Vec::new());
        for repo in w.session_repos() {
            let Some(list) = self.mrs.get(&repo.path) else {
                continue;
            };
            let state = list.read(cx);
            if state.value.is_none() && state.error.is_none() {
                loading = true;
            }
            if let Some(err) = &state.error {
                let line = err.split_whitespace().collect::<Vec<_>>().join(" ");
                let text = match self.mrs.len() {
                    1 => line,
                    _ => format!("{}: {line}", w.name_of(&repo.path)),
                };
                errors.push(text);
            }
        }
        if loading && rows.is_empty() {
            rows.push(Row {
                item: Item::Notice {
                    text: "Loading…".into(),
                    error: false,
                },
                indices: vec![],
            });
        }
        for text in errors {
            rows.push(Row {
                item: Item::Notice { text, error: true },
                indices: vec![],
            });
        }
        rows
    }
}
