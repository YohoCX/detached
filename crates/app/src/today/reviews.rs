//! Merge requests of others that wait for my review.

use std::collections::{HashMap, HashSet};

use detached_core::types::MergeRequest;
use gpui_kit::{App, IntoElement, SharedString};
use kernel::forge::Listed;
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::Icon;
use kit::controls::button;
use kit::patterns::{ListRow, list_row, section};

use crate::{forge, util};

fn line(repo: &str, mr: &MergeRequest, cx: &App) -> ListRow {
    let name = Workspace::get(cx).name_of(repo);
    let number = forge::number(mr);
    let under = format!("{name} {number} by {}", mr.author);
    let show = {
        let (repo, number) = (repo.to_owned(), mr.number);
        move |window: &mut gpui_kit::Window, cx: &mut App| {
            forge::show_mr(cx, window, repo.clone(), number);
        }
    };
    let open = show.clone();
    list_row(
        SharedString::from(format!("today.review.{name}.{}", mr.number)),
        mr.title.clone(),
    )
    .under(under)
    .leading(Icon::Mr)
    .aside(util::ago(mr.updated, util::now()))
    .action(
        button(
            SharedString::from(format!("today.review.open.{name}.{}", mr.number)),
            "Open",
        )
        .quiet()
        .on_click(move |_, window, cx| open(window, cx)),
    )
    .on_click(move |_, window, cx| show(window, cx))
}

pub(super) fn section_of(
    lists: &HashMap<String, Interest<Listed>>,
    cx: &App,
) -> Option<impl IntoElement + use<>> {
    let w = Workspace::get(cx);
    let mut seen = HashSet::new();
    let mut all = Vec::new();
    let mut failed = Vec::new();
    for (repo, list) in lists {
        let res = list.read(cx);
        if let Some(Listed::Mrs(mrs)) = &res.value {
            let new = mrs.iter().filter(|mr| seen.insert(mr.web_url.clone()));
            all.extend(new.map(|mr| (repo, mr)));
        }
        if let Some(why) = res.known().error() {
            failed.push((
                w.name_of(repo).to_owned(),
                util::first_line(why).to_owned(),
                list.resource().clone(),
            ));
        }
    }
    all.sort_by_key(|(_, mr)| std::cmp::Reverse(mr.updated));
    failed.sort_by(|a, b| a.0.cmp(&b.0));
    let mut rows: Vec<_> = all
        .into_iter()
        .map(|(repo, mr)| line(repo, mr, cx))
        .collect();
    if !failed.is_empty() {
        let names = failed
            .iter()
            .map(|(name, _, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let under = failed
            .iter()
            .map(|(name, why, _)| match failed.len() {
                1 => why.clone(),
                _ => format!("{name}: {why}"),
            })
            .collect::<Vec<_>>()
            .join(" · ");
        let retry: Vec<_> = failed.into_iter().map(|(_, _, res)| res).collect();
        let again = button("today.reviews.again", "Try again")
            .quiet()
            .on_click(move |_, _, cx| {
                for res in &retry {
                    res.update(cx, |r, cx| r.refresh(cx));
                }
            });
        rows.push(
            list_row("today.reviews.failed", format!("{names} could not be read"))
                .tone(Tone::Dim)
                .under(under)
                .action(again),
        );
    }
    (!rows.is_empty()).then(|| section("today.reviews", "Waiting for your review").rows(rows))
}
