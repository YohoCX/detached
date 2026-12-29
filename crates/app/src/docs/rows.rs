//! Doc formatting, filtering, repo picker, no-index prompt and section grouping.

use detached_core::docs::{Doc, Docs, Kind};
use gpui_kit::{
    AnyElement, App, Context, IntoElement, ParentElement, SharedString, Styled, Window,
};
use kernel::doc::Location;
use kernel::workspace::Workspace;
use kit::basis::column;
use kit::controls::{MenuButton, button};
use kit::fuzzy;
use kit::patterns::{banner, empty, section};

use super::{DocsApp, preview};
use crate::repos;

pub(super) fn doc_title(d: &Doc) -> &str {
    if d.title.is_empty() || d.title == d.path {
        crate::util::base_name(&d.path)
    } else {
        d.title.as_str()
    }
}

/// The date of a decision; the folder of another, unless its group says it.
pub(super) fn doc_folder(d: &Doc) -> Option<String> {
    let (dir, name) = d.path.rsplit_once('/')?;
    let date = |s: &&str| s.bytes().all(|b| b.is_ascii_digit() || b == b'-');
    let before = match d.kind {
        Kind::Decision => name.get(..10).filter(date),
        Kind::Plan if dir == "docs/plans" => None,
        _ => Some(dir),
    };
    before.map(|words| format!("{words} · "))
}

pub(super) fn stale_note(count: usize) -> String {
    let newer = kit::fmt::count(count, "newer commit", "newer commits");
    format!("Possibly stale: {newer}")
}

fn doc_matches(d: &Doc, query: &str) -> bool {
    let stale = (!d.newer.is_empty()).then_some("stale");
    let mut texts = vec![d.title.as_str(), &d.path];
    texts.extend(
        [d.when.as_deref(), d.error.as_deref(), stale]
            .into_iter()
            .flatten(),
    );
    texts.extend(d.sections.iter().map(|s| s.heading.as_str()));
    fuzzy::among(query, &texts)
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

/// Its sections show under it. Of a decision they do not.
pub(super) fn folds(d: &Doc) -> bool {
    d.kind != Kind::Decision && !d.sections.is_empty()
}

/// The docs that have the words of `query`, by kind; no empty kinds.
pub(super) fn groups<'a>(
    docs: &'a Docs,
    query: &str,
) -> impl Iterator<Item = (&'static str, Vec<&'a Doc>)> {
    let kinds = [
        (Kind::Module, "Index"),
        (Kind::Plan, "Plans"),
        (Kind::Decision, "Decisions"),
        (Kind::Contract, "Contracts"),
        (Kind::Unindexed, "Not in the index"),
    ];
    kinds.into_iter().filter_map(move |(kind, name)| {
        let of = |d: &&Doc| d.kind == kind && doc_matches(d, query);
        let found: Vec<_> = docs.all.iter().filter(of).collect();
        (!found.is_empty()).then_some((name, found))
    })
}

impl DocsApp {
    pub(super) fn repo_picker(&self, cx: &mut Context<Self>) -> Option<MenuButton> {
        let this = cx.weak_entity();
        let pick = move |scope, _: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.set_repo_scope(scope, cx))
                .ok();
        };
        repos::repo_menu("docs.repo", &self.repo_scope, false, pick, cx)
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
                if is_empty && !self.fixed {
                    act = act.main();
                }
                (format!("{name} has no index of its docs."), Some(act))
            }
            (false, _) => (
                format!("{name} has no index of its docs. Reconnect to the host to create it."),
                None,
            ),
            (true, None) => {
                let mut act = button("docs.agents", "Open Agents settings")
                    .on_click(|_, _, cx| crate::settings::open(cx, "agents"));
                if !is_empty {
                    act = act.quiet();
                }
                (
                    format!("{name} has no index of its docs. Turn on an agent to create it."),
                    Some(act),
                )
            }
        };
        if is_empty {
            let state = match action {
                Some(act) => empty(text).button(act),
                None => empty(text),
            };
            state.id("docs.no-index").into_any_element()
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
        expandable: bool,
        ringed: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = SharedString::from(format!("docs.section.group.{title}"));
        let fold = cx.processor(move |this, on, _, cx| {
            match on {
                true => this.folded.insert(title),
                false => this.folded.remove(title),
            };
            cx.notify();
        });
        let head = section(id, title).count(docs.len()).on_fold(fold);
        if self.is_folded(title, cx) {
            return head.folded(true).into_any_element();
        }
        let (mut items, mut first_rows, mut started) = (Vec::new(), Vec::new(), false);
        for d in docs {
            let row = self.doc_row(repo, d, expandable, ringed == Some(d.path.as_str()), cx);
            let detail = self
                .open
                .contains(&d.path)
                .then(|| self.doc_detail(repo, d, cx));
            if !started {
                first_rows.push(row);
                if let Some(detail) = detail {
                    items.push(detail);
                    started = true;
                }
            } else {
                items.push(row.into_any_element());
                items.extend(detail);
            }
        }
        let head = head.rows(first_rows);
        column()
            .w_full()
            .gap_0()
            .child(head)
            .children(items)
            .into_any_element()
    }

    pub(super) fn sections_view(
        &self,
        repo: &str,
        docs: &Docs,
        query: &str,
        ringed: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        // All groups leave room for the arrow, so that their rows stand in one line.
        let expandable = docs.all.iter().any(folds);
        let mut out: Vec<_> = groups(docs, query)
            .map(|(name, docs)| self.doc_section(repo, name, &docs, expandable, ringed, cx))
            .collect();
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
            let state = empty("No matching docs.").id("docs.no-matches");
            out.push(state.button(clear).into_any_element());
        }
        out
    }
}
