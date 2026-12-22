//! Doc formatting, filtering, repo picker, no-index prompt and section grouping.

use detached_core::docs::{Doc, Docs, Kind};
use gpui_kit::{
    AnyElement, App, Context, IntoElement, ParentElement, SharedString, Styled,
    prelude::FluentBuilder,
};
use kernel::doc::Location;
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{code, column, heading, small};
use kit::controls::{button, item, menu, menu_button};
use kit::patterns::{banner, empty, section};
use kit::tokens::space;

use super::{DocsApp, empty_block, preview};
use crate::repos::RepoScope;

pub(super) fn doc_title(d: &Doc) -> &str {
    if d.title.is_empty() {
        d.path.rsplit_once('/').map_or(d.path.as_str(), |(_, f)| f)
    } else {
        d.title.as_str()
    }
}

pub(super) fn doc_folder(d: &Doc) -> Option<String> {
    if d.kind == Kind::Decision {
        let date = d
            .path
            .strip_prefix("docs/decisions/")
            .and_then(|rest| rest.get(..10))
            .unwrap_or_default();
        if !date.is_empty() {
            return Some(format!("{date} · "));
        }
    }
    d.path.rsplit_once('/').map(|(dir, _)| format!("{dir} · "))
}

pub(super) fn stale_note(count: usize) -> String {
    let unit = if count == 1 { "commit" } else { "commits" };
    format!("Possibly stale: {count} newer {unit}")
}

pub(super) fn doc_matches(d: &Doc, query: &str) -> bool {
    query.split_whitespace().all(|term| {
        let has = |text: &str| text.to_lowercase().contains(term);
        has(&d.title)
            || has(&d.path)
            || d.when.as_deref().is_some_and(has)
            || d.error.as_deref().is_some_and(has)
            || (!d.newer.is_empty() && "stale".contains(term))
            || d.sections.iter().any(|s| has(&s.heading))
    })
}

/// `path` in `repo`'s working tree, at `line`.
pub(super) fn at(repo: &str, path: &str, line: Option<u32>) -> Location {
    Location {
        repo: repo.into(),
        rev: None,
        path: path.into(),
        line,
        doc: None,
    }
}

pub(super) fn screen_detail(doc: &Doc) -> AnyElement {
    column()
        .gap(space::MD)
        .child(heading(doc_title(doc).to_owned()))
        .child(code(doc.path.clone()).dim())
        .when_some(doc.when.clone(), |d, when| {
            d.child(small(format!("Read when {when}.")).dim().wraps())
        })
        .when_some(doc.error.clone(), |d, err| {
            d.child(small(err).tone(Tone::Bad).wraps())
        })
        .when(!doc.newer.is_empty(), |d| {
            d.child(small(stale_note(doc.newer.len())).tone(Tone::Waits).wraps())
        })
        .when(!doc.sections.is_empty(), |d| {
            let sections = doc
                .sections
                .iter()
                .map(|s| code(format!(":{} {}", s.line, s.heading)));
            d.child(column().gap(space::XS).children(sections))
        })
        .into_any_element()
}

impl DocsApp {
    pub(super) fn repo_picker(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let workspace = Workspace::get(cx);
        if workspace.session_repos().len() < 2 {
            return None;
        }
        let label: SharedString = self
            .repo
            .as_deref()
            .map(|p| workspace.name_of(p).to_owned())
            .unwrap_or_else(|| "Repository".to_owned())
            .into();
        let (current, entity) = (self.repo.clone(), cx.entity());
        Some(menu_button(
            button("docs.repo", label).quiet().opens(),
            move |cx| {
                let w = Workspace::get(cx);
                w.session_repos()
                    .iter()
                    .enumerate()
                    .fold(menu(), |m, (i, repo)| {
                        let branch = Repo::get(cx, &repo.path)
                            .and_then(Repo::status)
                            .and_then(|s| s.branch.clone());
                        let place = match (branch, repo.read_only) {
                            (Some(b), true) => Some(format!("{b} · Read only")),
                            (None, true) => Some("Read only".into()),
                            (b, false) => b,
                        };
                        let (path, entity) = (repo.path.clone(), entity.clone());
                        let mut row = item(("menu.item", i), repo.name.clone())
                            .checked(current.as_deref() == Some(repo.path.as_str()))
                            .on_click(move |_, cx| {
                                let next = RepoScope::Pinned(path.clone());
                                entity.update(cx, |this, cx| this.set_repo_scope(next, cx));
                            });
                        if let Some(place) = place {
                            row = row.place(place);
                        }
                        m.item(row)
                    })
            },
        ))
    }

    pub(super) fn no_index(&self, repo: &str, is_empty: bool, cx: &App) -> AnyElement {
        let w = Workspace::get(cx);
        let (name, scope) = (w.name_of(repo), w.scope());
        let id = scope.id().clone();
        let provider = kernel::chat::default_provider_in(&id, cx);
        let repo = repo.to_string();
        let (text, action) = match (scope.is_connected(), provider) {
            (true, Some(provider)) => {
                let mut act =
                    button("docs.write-index", "Create index…").on_click(move |_, window, cx| {
                        preview::open(id.clone(), repo.clone(), provider, window, cx);
                    });
                if is_empty {
                    act = act.main();
                }
                (format!("{name} has no docs/INDEX.md."), Some(act))
            }
            (false, _) => (
                format!("{name} has no docs/INDEX.md. Reconnect to the host to create it."),
                None,
            ),
            (true, None) => {
                let mut act = button("docs.agents", "Open Agents settings")
                    .on_click(|_, _, cx| crate::settings::open(cx, "agents"));
                if !is_empty {
                    act = act.quiet();
                }
                (
                    format!("{name} has no docs/INDEX.md. Enable an agent to create it."),
                    Some(act),
                )
            }
        };
        if is_empty {
            let state = match action {
                Some(act) => empty(text).button(act),
                None => empty(text),
            };
            empty_block("docs.no-index", "No index", state)
        } else {
            let note = match action {
                Some(act) => banner("docs.no-index", text).button(act),
                None => banner("docs.no-index", text),
            };
            note.into_any_element()
        }
    }

    fn doc_section(
        &self,
        repo: &str,
        title: &'static str,
        docs: &[&Doc],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = docs.len();
        let section_id = SharedString::from(format!("docs.section.group.{title}"));
        let expandable = docs
            .iter()
            .any(|d| d.kind != Kind::Decision && !d.sections.is_empty());
        let (mut items, mut first_rows, mut started) = (Vec::new(), Vec::new(), false);
        for d in docs {
            let row = self.doc_row(repo, d, expandable, cx);
            let detail = self
                .open
                .contains(&d.path)
                .then(|| self.doc_detail(repo, d, cx));
            if !started {
                first_rows.push(row);
                if let Some(detail) = detail {
                    items.push(
                        section(section_id.clone(), title)
                            .count(count)
                            .rows(std::mem::take(&mut first_rows))
                            .into_any_element(),
                    );
                    items.push(detail);
                    started = true;
                }
            } else {
                items.push(row.into_any_element());
                items.extend(detail);
            }
        }
        if !started {
            return section(section_id, title)
                .count(count)
                .rows(first_rows)
                .into_any_element();
        }
        column().w_full().gap_0().children(items).into_any_element()
    }

    pub(super) fn sections_view(
        &self,
        repo: &str,
        docs: &Docs,
        query: &str,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        for (kind, heading) in [
            (Kind::Module, "Index"),
            (Kind::Plan, "Plans"),
            (Kind::Decision, "Decisions"),
            (Kind::Contract, "Contracts"),
        ] {
            let of: Vec<_> = docs
                .all
                .iter()
                .filter(|d| d.kind == kind && doc_matches(d, query))
                .collect();
            if !of.is_empty() {
                out.push(self.doc_section(repo, heading, &of, cx));
            }
        }
        if out.is_empty() && !query.is_empty() {
            let filter = self.filter.clone();
            let clear = button("docs.clear-search", "Clear search")
                .quiet()
                .on_click(move |_, window, cx| {
                    filter.update(cx, |f, cx| {
                        f.set_value("", window, cx);
                        f.focus(window, cx);
                    });
                });
            out.push(empty_block(
                "docs.no-matches",
                "No matching docs.",
                empty("No matching docs.").button(clear),
            ));
        }
        out
    }
}
