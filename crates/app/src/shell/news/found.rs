//! Pipelines that failed and Council's findings that are open.

use std::collections::{BTreeMap, HashMap, HashSet};

use detached_core::council::Run;
use detached_core::council::record::{Of, Started};
use detached_core::council::track::Fate;
use detached_core::types::{Pipeline, PipelineStatus};
use gpui_kit::App;
use kernel::council::Rounds;
use kernel::ui_state;
use kernel::waiting::Waiting;
use kernel::workspace::Workspace;
use kit::Tone;

use crate::shell::data::workspace_repos;
use crate::util;

const DISMISSED: &str = "rail.events.dismissed";
const DISMISSED_MOST: usize = 200;

#[derive(Clone)]
pub(super) struct Failure {
    pub(super) repo: String,
    pub(super) place: String,
    pub(super) pipeline: Pipeline,
}

#[derive(Clone)]
pub(super) struct Findings {
    pub(super) repo: String,
    pub(super) task: String,
    pub(super) round: String,
    pub(super) first: Option<String>,
}

#[derive(Clone)]
pub(super) enum Kind {
    Pipeline(Box<Failure>),
    Council(Findings),
}

#[derive(Clone)]
pub(super) struct News {
    pub(super) id: String,
    pub(super) at: i64,
    pub(super) label: String,
    /// The repository it is about, when the label does not name it.
    pub(super) place: Option<String>,
    pub(super) kind: Kind,
}

impl News {
    pub(super) fn tone(&self) -> (Tone, &'static str) {
        match self.kind {
            Kind::Pipeline(_) => (Tone::Bad, "The last pipeline of its branch failed"),
            Kind::Council(_) => (Tone::Waits, "Findings of Council that are still open"),
        }
    }
}

fn dismissed(cx: &App) -> Vec<String> {
    ui_state::get(DISMISSED, cx).unwrap_or_default()
}

pub(super) fn dismiss(id: String, cx: &mut App) {
    let mut ids = dismissed(cx);
    ids.retain(|known| *known != id);
    ids.push(id);
    let extra = ids.len().saturating_sub(DISMISSED_MOST);
    ids.drain(..extra);
    ui_state::set(DISMISSED, ids, cx);
}

fn council_subject(started: &Started, name: &str) -> String {
    let sub = &started.subject;
    match &sub.of {
        Of::Mr { number, title, .. } if title.is_empty() => format!("MR #{number}"),
        Of::Issue { number, title, .. } if title.is_empty() => format!("issue #{number}"),
        Of::Mr { number, title, .. } | Of::Issue { number, title, .. } => {
            format!("#{number} {}", util::clip(title, 36))
        }
        Of::Document { path } => util::folder_name(path).to_owned(),
        Of::Question { text } => util::clip(text, 36),
        Of::Branch if sub.branch.is_empty() => name.to_owned(),
        Of::Branch => format!("{name} ({})", sub.branch),
    }
}

fn rounds<'a>(cx: &'a App, repo: &str) -> Option<&'a Rounds> {
    if Workspace::get(cx).scope().id().is_local() {
        Waiting::get(cx).rounds(repo, cx)
    } else {
        kernel::council::loaded_rounds(cx, repo)
    }
}

/// What needs a look, the latest first.
pub(super) fn news(cx: &App) -> Vec<News> {
    let mut news: Vec<_> = workspace_repos(cx)
        .iter()
        .filter_map(|(repo, name, mission, _)| {
            let list = kernel::forge::loaded_pipelines(cx, repo)?.read(cx);
            let list = list.value.as_ref().filter(|_| list.error.is_none())?;
            Some(
                failures(list)
                    .into_iter()
                    .map(|p| failure(repo, name, mission, p)),
            )
        })
        .flatten()
        .chain(council(cx))
        .collect();
    let gone = dismissed(cx);
    news.retain(|n| !gone.contains(&n.id));
    news.sort_by_key(|n| std::cmp::Reverse(n.at));
    news
}

fn failure(repo: &str, name: &str, mission: &str, p: &Pipeline) -> News {
    let place = match mission == name {
        true => name.to_owned(),
        false => format!("{mission} · {name}"),
    };
    News {
        id: format!("ci:{repo}:{}", p.id),
        at: p.finished.or(p.started).unwrap_or(p.created),
        label: format!("CI failed · #{} on {}", p.id, p.ref_),
        place: Some(name.to_owned()),
        kind: Kind::Pipeline(Box::new(Failure {
            repo: repo.to_owned(),
            place,
            pipeline: p.clone(),
        })),
    }
}

/// The pipelines that are the last of their branch and workflow, and failed.
fn failures(list: &[Pipeline]) -> Vec<&Pipeline> {
    let mut last: BTreeMap<_, &Pipeline> = BTreeMap::new();
    for p in list {
        let key = (p.project.path.as_str(), p.ref_.as_str(), p.workflow_id);
        let known = last.entry(key).or_insert(p);
        if (p.created, p.id) > (known.created, known.id) {
            *known = p;
        }
    }
    let failed = |p: &&Pipeline| p.status == PipelineStatus::Failed;
    last.into_values().filter(failed).collect()
}

/// A round of a repository's checkout, with the findings of it that are open.
type Round<'a> = (&'a str, Vec<&'a str>);

/// The rounds with open findings, each finding where it was last seen.
fn open_rounds<'a>(rounds: &'a Rounds, task: &str) -> Vec<Round<'a>> {
    let mut found: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let track = rounds.tasks.get(task).and_then(|t| t.track.as_ref());
    let threads = track
        .into_iter()
        .flat_map(|track| track.threads.iter().map(move |t| (track, t)));
    for (track, thread) in threads.filter(|(_, t)| matches!(t.fate, Fate::Open | Fate::FixReady)) {
        let marks = track.rounds.iter().zip(&thread.marks).rev();
        let mut marks = marks.filter_map(|(r, mark)| Some((r, mark.as_ref()?.finding()?)));
        if let Some((round, id)) = marks.next() {
            found.entry(round).or_default().push(id);
        }
    }
    found.into_iter().collect()
}

/// The open findings of each round, once for all checkouts that share its record.
fn council(cx: &App) -> Vec<News> {
    let w = Workspace::get(cx);
    let repos = workspace_repos(cx);
    let shown: HashSet<&str> = repos.iter().map(|(r, ..)| w.path_key(r)).collect();
    let mut main_of: HashMap<&str, &str> = HashMap::new();
    let mut archived: HashSet<&str> = HashSet::new();
    for set in w.sessions() {
        for m in &set.members {
            if !set.visible() {
                archived.insert(w.path_key(&m.path));
            } else if m.state.usable() {
                main_of.entry(&m.path).or_insert(&m.repo);
            }
        }
    }
    let mut seen = HashSet::new();
    let mut news = Vec::new();
    for (repo, name, _, mission) in &repos {
        let Some(known) = rounds(cx, repo) else {
            continue;
        };
        let main = main_of.get(repo.as_str()).copied().unwrap_or(repo);
        for task in known.tasks.keys() {
            for (round, open) in open_rounds(known, task) {
                let record = known.records.get(&(task.clone(), round.to_owned()));
                let started = record.and_then(|r| r.started.as_ref());
                let of_round = |r: &&Run| r.task == *task && r.round == round;
                let run = known.runs.iter().find(of_round);
                let (Some(started), Some(run)) = (started, run) else {
                    continue;
                };
                let open = open
                    .iter()
                    .filter(|id| run.findings.iter().any(|f| f.id == **id));
                let open: Vec<_> = open.copied().collect();
                if open.is_empty() || started.session.as_ref().is_some_and(|s| s != mission) {
                    continue;
                }
                let subject = Some(started.subject.repo.as_str()).filter(|r| !r.is_empty());
                let key = subject.map(|s| w.path_key(s));
                if key.is_some_and(|k| !shown.contains(k) && archived.contains(k)) {
                    continue;
                }
                let own = w.path_key(repo);
                let owner = match (subject, key) {
                    (Some(subject), Some(key)) if shown.contains(key) => {
                        if key != own {
                            continue;
                        }
                        subject
                    }
                    _ => {
                        let of_main = w.path_key(main);
                        if of_main != own && shown.contains(of_main) && rounds(cx, main).is_some() {
                            continue;
                        }
                        subject.unwrap_or(main)
                    }
                };
                let id = format!("council:{owner}:{task}:{round}");
                if !seen.insert((w.path_key(owner), task, round)) {
                    continue;
                }
                let noun = if open.len() == 1 {
                    "finding"
                } else {
                    "findings"
                };
                let about = council_subject(started, name);
                let branch = matches!(started.subject.of, Of::Branch);
                news.push(News {
                    id,
                    at: run.started_at / 1000,
                    label: format!("Council review of {about}: {} {noun}", open.len()),
                    place: (!branch).then(|| name.clone()),
                    kind: Kind::Council(Findings {
                        repo: repo.clone(),
                        task: task.clone(),
                        round: round.to_owned(),
                        first: open.first().map(|id| (*id).to_owned()),
                    }),
                });
            }
        }
    }
    news
}

/// The lines of a log that say what failed, or its last ones.
pub(super) fn in_short(raw: &str) -> String {
    let lines: Vec<&str> = raw.lines().collect();
    let interesting: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|l| {
            let low = l.to_ascii_lowercase();
            low.contains("failed")
                || low.contains("error[")
                || low.contains("error:")
                || low.contains("panicked at")
                || low.contains("assertion")
                || low.contains("test result:")
        })
        .take(18)
        .collect();
    if !interesting.is_empty() {
        return interesting.join("\n");
    }
    let tail: Vec<&str> = lines
        .into_iter()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .take(12)
        .collect();
    tail.into_iter().rev().collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_pipeline_of_a_branch_and_workflow_counts_as_failed() {
        use detached_core::types::Project;

        let make = |id, ref_: &str, wf, created, status| Pipeline {
            id,
            workflow_id: wf,
            project: Project {
                host: "gh".into(),
                path: "org/app".into(),
            },
            status,
            ref_: ref_.into(),
            sha: "abc".into(),
            source: "push".into(),
            created,
            started: Some(created),
            finished: Some(created),
            web_url: String::new(),
            cancellable: false,
            retryable: false,
        };
        let list = vec![
            make(1, "feat", Some(10), 100, PipelineStatus::Failed),
            make(2, "feat", Some(20), 200, PipelineStatus::Success),
            make(3, "main", Some(10), 100, PipelineStatus::Failed),
            make(4, "main", Some(10), 200, PipelineStatus::Success),
            make(5, "green", None, 100, PipelineStatus::Success),
        ];
        let got: Vec<u64> = failures(&list).into_iter().map(|p| p.id).collect();
        assert_eq!(got, [1]);
    }
}
