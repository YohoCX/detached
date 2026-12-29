//! Background loads for Search Everywhere merge requests and saved chat words.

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
                        search.matches = Some(found.unwrap_or_default().into_iter().collect());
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
                    title: format!("{} {}", mr.label(), mr.title),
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

/// Normalizes a pasted file query: strips a trailing line place, turns `\` into `/`, and trims a
/// matching repository folder (narrowing `repos` to it).
pub(super) fn file_query(
    raw: &str,
    repos: Vec<String>,
) -> Option<(String, Option<u32>, Vec<String>)> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let (path, line) = detached_core::links::split_place(raw);
    let inside = repos
        .iter()
        .filter_map(|repo| {
            let rel = detached_core::any_path::inside_slashed(path, repo)?;
            (!rel.is_empty()).then(|| (repo.len(), repo.clone(), rel))
        })
        .max_by_key(|(len, _, _)| *len);
    let (query, repos) = match inside {
        Some((_, repo, rel)) => (rel, vec![repo]),
        None => {
            let slashed = path.replace('\\', "/");
            let mut clean = slashed.as_str();
            while let Some(rest) = clean.strip_prefix("./") {
                clean = rest;
            }
            (clean.to_owned(), repos)
        }
    };
    (!query.is_empty()).then_some((query, line, repos))
}

#[cfg(test)]
mod tests {
    use super::file_query;

    #[test]
    fn file_query_splits_place_normalizes_slashes_and_strips_repo_root() {
        let unix = vec!["/work/api".into(), "/work/web".into()];
        assert_eq!(
            file_query("src/main.rs:42:7", unix.clone()),
            Some(("src/main.rs".into(), Some(42), unix.clone()))
        );
        assert_eq!(
            file_query(r".\sub\leaf.txt#L12-L20", unix.clone()),
            Some(("sub/leaf.txt".into(), Some(12), unix.clone()))
        );
        assert_eq!(
            file_query("/work/web/notes.txt:2", unix),
            Some(("notes.txt".into(), Some(2), vec!["/work/web".into()]))
        );
        let win = vec![r"C:\work\api".into(), r"C:\work\web".into()];
        assert_eq!(
            file_query(r"C:\work\web\src\main.rs:10", win),
            Some(("src/main.rs".into(), Some(10), vec![r"C:\work\web".into()]))
        );
        assert_eq!(file_query("  #L42 ", vec!["/work/api".into()]), None);
    }
}
