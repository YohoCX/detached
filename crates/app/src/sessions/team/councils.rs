//! What Councils found in the mission's repositories and nobody closed yet.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use detached_core::council::track::Fate;
use gpui_kit::{App, Context, SharedString};
use kernel::council::{self as rounds, Rounds};
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::controls::dot;
use kit::patterns::{ListRow, list_row};

use super::Team;
use crate::council;

#[derive(Default)]
pub(super) struct Councils(HashMap<String, Interest<Rounds>>);

impl Councils {
    pub fn follow(&mut self, cx: &mut Context<Team>) {
        let repos: Vec<_> = (Workspace::get(cx).session_repos().iter())
            .map(|r| r.path.clone())
            .collect();
        self.0.retain(|path, _| repos.contains(path));
        for path in repos {
            if let Entry::Vacant(slot) = self.0.entry(path) {
                let all = rounds::rounds(cx, slot.key());
                slot.insert(Interest::shared_view(all, cx));
            }
        }
    }

    pub fn findings(&self, cx: &App) -> Vec<ListRow> {
        let w = Workspace::get(cx);
        let mut rows = Vec::new();
        for repo in w.session_repos() {
            let all = self.0.get(&repo.path).and_then(|i| i.loaded(cx));
            let Some(all) = all.and_then(|r| r.value.as_ref()) else {
                continue;
            };
            for (task, entry) in &all.tasks {
                let Some(track) = entry.track.as_ref().filter(|t| !t.running) else {
                    continue;
                };
                for thread in &track.threads {
                    let marks = track.rounds.iter().zip(&thread.marks).rev();
                    let last = marks.filter_map(|(r, m)| Some((r, m.as_ref()?.finding()?)));
                    let Some((round, id)) = last.into_iter().next() else {
                        continue;
                    };
                    let (tone, how) = match thread.fate {
                        Fate::Open => (Tone::Waits, "open"),
                        Fate::FixReady => (Tone::Good, "fix ready"),
                        _ => continue,
                    };
                    if !all.belongs_to(task, round, &repo.path, Some(w.session_id()), cx) {
                        continue;
                    }
                    let key =
                        SharedString::from(format!("team.found.{}.{task}.{round}.{id}", repo.path));
                    let at = (
                        repo.path.clone(),
                        task.clone(),
                        round.clone(),
                        id.to_string(),
                    );
                    let row = list_row(key, thread.title.clone())
                        .leading(dot(tone, how))
                        .aside(how)
                        .on_click(move |_, _, cx| {
                            let (repo, task, round, id) = &at;
                            council::show_finding(repo, task, round, Some(id), cx);
                        });
                    rows.push(match w.session_repos().len() {
                        1 => row,
                        _ => row.under(repo.name.clone()),
                    });
                }
            }
        }
        rows
    }
}
