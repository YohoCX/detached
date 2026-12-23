//! The changed files of a mission, by repository.

use gpui_kit::{App, IntoElement, Styled, div};
use kit::Tone;
use kit::basis::{Icon, tiny};
use kit::controls::counts;
use kit::patterns::{ListRow, Section, list_row, section};
use kit::tokens::ICON_SMALL;

use super::super::changed::ChangedFile;
use super::super::changes;
use super::facts::Facts;
use crate::util::{Status, status_of};

/// More of one repository are in Changes.
const SHOWN: usize = 8;

pub(super) fn changed(facts: &Facts, cx: &App) -> Vec<Section> {
    let repo = |(at, repo): (usize, &super::facts::RepoFacts)| {
        let files = repo.files(cx).filter(|files| !files.is_empty())?;
        let more = files.len().saturating_sub(SHOWN);
        let rows = files.iter().take(SHOWN).enumerate();
        let rows = rows.map(|(i, f)| file(format!("mission.file.{at}.{i}"), f));
        let more = (more > 0).then(|| {
            let path = repo.path.clone();
            list_row(("mission.more", at), format!("{more} more"))
                .leading(div().size(ICON_SMALL))
                .on_click(move |_, w, cx| changes::show_work(path.clone(), w, cx))
        });
        Some(
            section(("mission.repo", at), repo.name.clone())
                .icon(Icon::Repo)
                .count(files.len())
                .rows(rows.chain(more)),
        )
    };
    facts.repos.iter().enumerate().filter_map(repo).collect()
}

fn file(id: String, file: &ChangedFile) -> ListRow {
    let doc = file.doc.clone();
    row(id, file).on_click(move |_, w, cx| changes::show(doc.clone(), w, cx))
}

/// A changed file: where it is, its name and its lines.
pub(in crate::sessions) fn row(id: String, file: &ChangedFile) -> ListRow {
    let path = &file.doc.path;
    let (folder, name) = path
        .rsplit_once('/')
        .map_or(("", path.as_str()), |(_, name)| {
            path.split_at(path.len() - name.len())
        });
    let end = match file.lines {
        Some((added, removed)) => counts(added, removed).columns().into_any_element(),
        None => div().into_any_element(),
    };
    let status = status_of(&file.change);
    let word = match status {
        Status::Modified => "",
        Status::Conflict => "conflict",
        Status::Untracked | Status::Added => "new",
        Status::Deleted => "deleted",
        Status::Renamed => "renamed",
    };
    let tone = match status {
        Status::Conflict | Status::Deleted => Tone::Bad,
        _ => Tone::Faint,
    };
    let row = list_row(gpui_kit::SharedString::from(id), name.to_owned())
        .facts(tiny(word).tone(tone))
        .leading(div().size(ICON_SMALL))
        .trailing(end);
    match folder {
        "" => row,
        folder => row.folder(folder.to_owned()),
    }
}
