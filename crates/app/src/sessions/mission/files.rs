//! The changed files of a mission, as one summary section.

use std::collections::HashSet;

use gpui_kit::{App, Entity, IntoElement, ParentElement, SharedString, Styled, div};
use kit::Tone;
use kit::basis::{row as hrow, tiny};
use kit::controls::counts;
use kit::patterns::{ListRow, Section, list_row, section};
use kit::tokens::{ICON_SMALL, space, width};

use super::super::changed::ChangedFile;
use super::super::changes;
use super::facts::{Facts, RepoFacts};
use super::{Mission, behind};
use crate::files::changed_row;

pub(super) fn changed(
    facts: &Facts,
    unfolded: &HashSet<String>,
    view: Entity<Mission>,
    cx: &App,
) -> Option<Section> {
    let repos: Vec<(usize, &RepoFacts, Vec<ChangedFile>)> = facts
        .repos
        .iter()
        .enumerate()
        .filter_map(|(at, repo)| {
            let files = repo.files(cx).filter(|f| !f.is_empty())?;
            Some((at, repo, files))
        })
        .collect();
    let all = section("mission.changes", "Changes");
    let commits = facts.unpushed(cx) as usize;
    let push =
        (commits > 0).then(|| format!("{} to push", kit::fmt::count(commits, "commit", "commits")));
    if repos.is_empty() {
        return behind::head(all, push.into_iter().collect(), &view, facts, cx);
    }
    let total_files: usize = repos.iter().map(|(.., f)| f.len()).sum();
    let files_text = kit::fmt::count(total_files, "file", "files");
    let summary = match repos.len() {
        1 => files_text,
        n => format!(
            "{}, {files_text}",
            kit::fmt::count(n, "repository", "repositories")
        ),
    };
    let mut rows = Vec::new();
    if total_files <= super::LIMIT {
        let several = repos.len() > 1;
        for (at, repo, files) in &repos {
            for (i, f) in files.iter().enumerate() {
                let mut f = f.clone();
                if several {
                    let was = f.change.orig_path.as_mut();
                    for path in [&mut f.change.path].into_iter().chain(was) {
                        *path = format!("{}/{path}", repo.name);
                    }
                }
                rows.push(file(format!("mission.file.{at}.{i}"), &f));
            }
        }
    } else {
        for (at, repo, files) in repos.iter().take(super::LIMIT) {
            let is_open = unfolded.contains(&repo.path);
            let open_path = repo.path.clone();
            let toggle_path = repo.path.clone();
            let view_toggle = view.clone();
            let row = list_row(("mission.repo", *at), repo.name.clone());
            let row = match facts.row(&repo.path, cx).and_then(behind::words) {
                Some(behind) => row.beside(behind),
                None => row,
            };
            rows.push(
                row.tip(repo.name.clone())
                    .branch(0, Some(is_open))
                    .on_fold(move |open, _, cx| {
                        view_toggle.update(cx, |this, cx| {
                            if open {
                                this.unfolded_repos.insert(toggle_path.clone());
                            } else {
                                this.unfolded_repos.remove(&toggle_path);
                            }
                            cx.notify();
                        });
                    })
                    .trailing(repo_counts(files))
                    .on_click(move |_, w, cx| changes::show_work(open_path.clone(), w, cx)),
            );
            if is_open {
                for (i, f) in files.iter().take(super::LIMIT).enumerate() {
                    rows.push(file(format!("mission.file.{at}.{i}"), f).branch(1, None));
                }
                let more = files.len().saturating_sub(super::LIMIT);
                if more > 0 {
                    let path = repo.path.clone();
                    rows.push(
                        list_row(("mission.more", *at), format!("{more} more"))
                            .branch(1, None)
                            .on_click(move |_, w, cx| changes::show_work(path.clone(), w, cx)),
                    );
                }
            }
        }
        rows.push(
            list_row("mission.changes.all", "All changes")
                .branch(0, None)
                .tone(Tone::Dim)
                .on_click(|_, w, cx| changes::show_all(w, cx)),
        );
    }
    let all = all
        .folded(super::folded("changes", false, cx))
        .on_fold(|to, w, cx| super::set_folded("changes", to, w, cx))
        .rows(rows);
    let words = [summary].into_iter().chain(push).collect();
    behind::head(all, words, &view, facts, cx)
}

fn repo_counts(files: &[ChangedFile]) -> impl IntoElement + use<> {
    let (mut added, mut removed, mut has_lines) = (0, 0, false);
    for f in files {
        if let Some((a, r)) = f.lines {
            added += a;
            removed += r;
            has_lines = true;
        }
    }
    let count_col = div()
        .flex()
        .justify_end()
        .w(width::count())
        .child(tiny(files.len().to_string()).faint().mono());
    let line_cols = match has_lines {
        true => counts(added, removed).columns().into_any_element(),
        false => hrow()
            .gap(space::XS)
            .child(div().w(width::count()))
            .child(div().w(width::count()))
            .into_any_element(),
    };
    hrow().child(count_col).child(line_cols)
}

fn file(id: String, file: &ChangedFile) -> ListRow {
    let doc = file.doc.clone();
    row(id, file).on_click(move |_, w, cx| changes::show(doc.clone(), w, cx))
}

/// A changed file: where it is, its name and its lines.
pub(in crate::sessions) fn row(id: String, file: &ChangedFile) -> ListRow {
    let end = match file.lines {
        Some((added, removed)) => counts(added, removed).columns().into_any_element(),
        None => div().into_any_element(),
    };
    changed_row(SharedString::from(id), &file.change)
        .leading(div().size(ICON_SMALL))
        .trailing(end)
}
