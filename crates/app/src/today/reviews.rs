//! Merge requests of others that wait for my review.

use std::collections::{HashMap, HashSet};

use detached_core::types::MergeRequest;
use gpui_kit::{App, IntoElement, SharedString};
use kernel::forge::Listed;
use kernel::resource::Interest;
use kernel::workspace::Workspace;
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
    let mut seen = HashSet::new();
    let mut all = Vec::new();
    for (repo, list) in lists {
        if let Some(Listed::Mrs(mrs)) = &list.read(cx).value {
            let new = mrs.iter().filter(|mr| seen.insert(mr.web_url.clone()));
            all.extend(new.map(|mr| (repo, mr)));
        }
    }
    all.sort_by_key(|(_, mr)| std::cmp::Reverse(mr.updated));
    let rows: Vec<_> = all
        .into_iter()
        .map(|(repo, mr)| line(repo, mr, cx))
        .collect();
    (!rows.is_empty()).then(|| section("today.reviews", "Waiting for your review").rows(rows))
}
