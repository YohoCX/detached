//! The mission's Councils, and what they found and nobody closed yet.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use detached_core::council::Run;
use detached_core::council::record::{Ending, State};
use detached_core::council::track::Track;
use gpui_kit::{App, Context, SharedString};
use kernel::calls::{CouncilAction, CouncilRef};
use kernel::council::live::{self, Council, Phase};
use kernel::council::owner::council_mission;
use kernel::council::{self as rounds, Rounds};
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::Icon;
use kit::controls::{Button, dot, icon_button};
use kit::patterns::{ListRow, Section, list_row, section};

use super::super::mission::facts::{Facts, set};
use super::super::mission::{LIMIT, acts, folded, set_folded};
use crate::council::{self, Prefill};
use crate::panel;

#[derive(Default)]
pub(in crate::sessions) struct Councils(HashMap<String, Interest<Rounds>>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Life {
    Running,
    Paused,
    Ended,
}

impl Life {
    fn live(self) -> bool {
        self != Self::Ended
    }
}

struct Row {
    id: CouncilRef,
    title: String,
    /// When it began, in Unix milliseconds.
    at: i64,
    life: Life,
    aside: String,
    stands: (&'static str, Tone),
}

pub(super) fn stop(id: CouncilRef, cx: &mut App) {
    let scope = Workspace::get(cx).scope().clone();
    acts::report(scope.council_action(cx, id, CouncilAction::Stop), cx);
}

fn far(c: &Council) -> String {
    match council::council_progress(c) {
        _ if council::council_paused(c) => "paused".into(),
        (_, 0) => "preparing".into(),
        (done, all) => format!("{done} of {all} done"),
    }
}

fn live_row(c: &Council) -> Row {
    let paused = council::council_paused(c);
    let life = if paused {
        Life::Paused
    } else if council::council_active(c) {
        Life::Running
    } else {
        Life::Ended
    };
    let ending = match c.phase {
        Phase::Failed(_) => Some(Ending::Failed),
        _ => c.state.ending(),
    };
    let run = c.state.run(&c.task, &c.run);
    Row {
        id: c.id(),
        title: c.title(),
        at: Some(c.state.at).filter(|at| *at > 0).unwrap_or(c.asked),
        life,
        aside: if life.live() {
            far(c)
        } else {
            council::told(&run, Some(&c.state), ending)
        },
        stands: if paused {
            ("Paused", Tone::Waits)
        } else {
            council::stands(&run, Some(&c.state), None, ending)
        },
    }
}

fn recorded_row(repo: &str, run: &Run, state: &State, track: Option<&Track>) -> Option<Row> {
    let started = state.started.as_ref()?;
    let ending = Some(state.ending().unwrap_or(Ending::Interrupted));
    Some(Row {
        id: CouncilRef {
            repo: repo.into(),
            task: run.task.clone(),
            run: run.round.clone(),
        },
        title: live::title_of(&started.mode, &started.subject),
        at: run.started_at,
        life: Life::Ended,
        aside: council::told(run, Some(state), ending),
        stands: council::stands(run, Some(state), track, ending),
    })
}

/// `repo` names its repository where the mission has several.
fn draw(at: usize, row: Row, repo: Option<String>) -> ListRow {
    let title = row.title.replace('`', "");
    let (word, tone) = row.stands;
    let (id, stopped) = (row.id.clone(), row.id);
    let line = list_row(("mission.council", at), title.clone())
        .says(format!("{title} · {}", row.aside))
        .tip(format!("{title}\n{word}"))
        .leading(dot(tone, word))
        .aside(row.aside)
        .on_click(move |_, _, cx| {
            council::show_finding(&id.repo, &id.task, &id.run, None, cx);
        });
    let line = match repo {
        Some(repo) => line.beside(repo),
        None => line,
    };
    match row.life.live() {
        true => line.action(
            icon_button("stop", Icon::Stop, "Stop")
                .on_click(move |_, _, cx| stop(stopped.clone(), cx)),
        ),
        false => line,
    }
}

/// Starts a Council over the mission's branch, in the first repository that it changed.
fn plus(facts: &Facts, cx: &App) -> Button {
    let w = Workspace::get(cx);
    let scope = w.scope().clone();
    let repos = facts.repos.iter().filter(|r| !w.is_read_only(&r.path));
    let repo = repos.min_by_key(|r| r.files(cx).is_none_or(|files| files.is_empty()));
    let at = repo.map(|r| {
        let target = facts
            .row(&r.path, cx)
            .and_then(|row| row.target.clone().ok());
        (r.path.clone(), target.map(Prefill::Branch))
    });
    let label = match at {
        Some(_) => "Start a Council",
        None => "A Council needs a repository in the mission",
    };
    icon_button("mission.councils.add", Icon::Plus, label)
        .disabled(at.is_none())
        .on_click(move |_, w, cx| {
            if let Some((repo, over)) = at.clone() {
                council::open_form(scope.clone(), repo, over, w, cx);
            }
        })
}

impl Councils {
    pub fn follow<V: 'static>(&mut self, cx: &mut Context<V>) {
        let repos: Vec<_> = (Workspace::get(cx).session_repos().iter())
            .map(|r| r.path.clone())
            .collect();
        self.0.retain(|path, _| repos.contains(path));
        for path in repos {
            // Another workspace may have a repository at the same path.
            let all = rounds::rounds(cx, &path);
            if self.0.get(&path).map(Interest::resource) != Some(&all) {
                self.0.insert(path, Interest::shared_view(all, cx));
            }
        }
    }

    fn loaded<'a>(&self, repo: &str, cx: &'a App) -> Option<&'a Rounds> {
        self.0.get(repo)?.loaded(cx)?.value.as_ref()
    }

    /// All that run, then the latest round of each other task, the newest first.
    fn rows(&self, cx: &App) -> Vec<Row> {
        let w = Workspace::get(cx);
        let (scope, id) = (w.scope().id(), w.session_id());
        let recorded = w.session_checkouts().filter_map(|repo| {
            let all = self.loaded(&repo.path, cx)?;
            let ours = |r: &&Run| all.belongs_to(&r.task, &r.round, &repo.path, Some(id), cx);
            Some(all.runs.iter().filter(ours).filter_map(|r| {
                let state = all.records.get(&(r.task.clone(), r.round.clone()))?;
                let track = all.tasks.get(&r.task).and_then(|t| t.track.as_ref());
                Some((
                    state.ended.is_some(),
                    recorded_row(&repo.path, r, state, track)?,
                ))
            }))
        });
        let recorded: Vec<_> = recorded.flatten().collect();
        let ended = |run: &str| recorded.iter().any(|(ended, r)| *ended && r.id.run == run);
        let mut rows: Vec<_> = (live::all_in(scope, cx).iter())
            .map(|c| c.read(cx))
            .filter(|c| council_mission(scope, c, cx).0 == id && !ended(&c.run))
            .map(live_row)
            .collect();
        for (_, row) in recorded {
            if rows.iter().all(|r| r.id.run != row.id.run) {
                rows.push(row);
            }
        }
        rows.sort_by_key(|r| Reverse((r.life.live(), r.at)));
        let mut seen = HashSet::new();
        rows.retain(|r| seen.insert((r.id.repo.clone(), r.id.task.clone())) || r.life.live());
        rows
    }

    pub fn any(&self, cx: &App) -> bool {
        !self.rows(cx).is_empty() || !self.findings("mission.found", cx).is_empty()
    }

    /// None in the plain checkouts.
    pub fn group(&self, facts: &Facts, cx: &App) -> Option<Section> {
        set(cx)?;
        let head = section("mission.councils", "Councils").action(plus(facts, cx));
        let mut rows = self.rows(cx);
        let mut found = self.findings("mission.found", cx);
        if rows.is_empty() && found.is_empty() {
            return Some(head);
        }
        let all = rows.len();
        let said = summary(&rows);
        let more_found = found.len() > LIMIT;
        rows.truncate(LIMIT);
        found.truncate(LIMIT);
        let several = facts.repos.len() > 1;
        let rows = rows.into_iter().enumerate().map(|(at, row)| {
            let repo = several.then(|| Workspace::get(cx).name_of(&row.id.repo).to_owned());
            draw(at, row, repo)
        });
        let more = (all > LIMIT || more_found).then(|| {
            list_row("mission.councils.all", "All Councils")
                .on_click(|_, w, cx| panel::open_tool("council", w, cx))
        });
        Some(
            head.summary(said)
                .folded(folded("councils", false, cx))
                .on_fold(|to, _, cx| set_folded("councils", to, cx))
                .rows(rows.chain(found).chain(more)),
        )
    }

    pub fn findings(&self, prefix: &str, cx: &App) -> Vec<ListRow> {
        let w = Workspace::get(cx);
        let mut rows = Vec::new();
        for repo in w.session_checkouts() {
            let Some(all) = self.loaded(&repo.path, cx) else {
                continue;
            };
            for (task, entry) in &all.tasks {
                let Some(track) = &entry.track else {
                    continue;
                };
                for thread in &track.threads {
                    let found = thread.standing(&track.rounds).find(|(round, _)| {
                        all.records
                            .get(&(task.clone(), (*round).into()))
                            .is_some_and(|s| s.ended.is_some())
                            && all.belongs_to(task, round, &repo.path, Some(w.session_id()), cx)
                    });
                    let Some((round, id)) = found else {
                        continue;
                    };
                    let key =
                        SharedString::from(format!("{prefix}.{}.{task}.{round}.{id}", repo.path));
                    let at = (
                        repo.path.clone(),
                        task.clone(),
                        round.to_string(),
                        id.to_string(),
                    );
                    let Some(row) = council::thread_row(key, thread) else {
                        continue;
                    };
                    let row = row.on_click(move |_, _, cx| {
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

fn summary(rows: &[Row]) -> String {
    let running = rows.iter().filter(|r| r.life == Life::Running).count();
    let paused = rows.iter().filter(|r| r.life == Life::Paused).count();
    let ended = rows.len() - running - paused;
    [(running, "running"), (paused, "paused"), (ended, "ended")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, word)| format!("{n} {word}"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(life: Life) -> Row {
        Row {
            id: CouncilRef {
                repo: String::new(),
                task: String::new(),
                run: String::new(),
            },
            title: String::new(),
            at: 0,
            life,
            aside: String::new(),
            stands: ("", Tone::Dim),
        }
    }

    #[test]
    fn paused_councils_are_summarized_as_paused_and_not_running() {
        assert_eq!(summary(&[row(Life::Paused)]), "1 paused");
        assert_eq!(
            summary(&[row(Life::Running), row(Life::Paused), row(Life::Ended)]),
            "1 running, 1 paused, 1 ended"
        );
        assert_eq!(summary(&[row(Life::Ended), row(Life::Ended)]), "2 ended");
    }
}
