//! What other verticals call on `waiting`.

use gpui_kit::{App, Entity};
use kernel::calls::{CommitComparison, Scope, ScopeId};
use kernel::council::owner::{council_owner, run_mission};
use kernel::doc::{DiffDoc, Doc};
pub(crate) use kernel::waiting::asks_in;
use kernel::waiting::{Entry, Kind, Waiting, council_doc, owning_chat};
use kernel::workspace::Workspace;
use kit::Tone;

use crate::remote::machine_name;
use crate::{chat, council};

pub(crate) fn checkout_name(entry: &Entry, cx: &App) -> String {
    match &entry.scope {
        Some(scope) => (Workspace::get(cx).name_of_in(scope, &entry.repo)).to_owned(),
        None => chat::label(&entry.repo, cx),
    }
}

pub(crate) fn detail(entry: &Entry, cx: &App) -> String {
    let checkout = checkout_name(entry, cx);
    let title = match &entry.kind {
        Kind::Ask { title, .. } | Kind::Fix { title, .. } => title.as_str(),
        Kind::Council { count, .. } => {
            return format!(
                "{checkout} · {}",
                kit::fmt::count(*count, "finding", "findings")
            );
        }
    };
    if title.is_empty() {
        checkout
    } else {
        let title = crate::util::short_text_paths(title, Some(&entry.repo), Some(64));
        format!("{checkout} · {title}")
    }
}

pub(crate) fn label(entry: &Entry, cx: &App) -> (&'static str, String, Tone) {
    let (label, signal) = match &entry.kind {
        Kind::Ask { question, .. } => (
            if *question {
                "Agent has a question"
            } else {
                "Permission requested"
            },
            Tone::Waits,
        ),
        Kind::Fix { .. } => ("Council fix ready", Tone::Good),
        Kind::Council { .. } => ("Council findings", Tone::Waits),
    };
    let detail = detail(entry, cx);
    let detail = match entry.scope.as_ref() {
        Some(scope) if !scope.is_local() => {
            format!("{} · {detail}", machine_name(&scope.machine, cx))
        }
        _ => detail,
    };
    (label, detail, signal)
}

pub(crate) fn entry_chat(entry: &Entry, cx: &App) -> Option<Entity<chat::Chat>> {
    let Kind::Ask { session, .. } = &entry.kind else {
        return None;
    };
    owning_chat(entry, session.entity_id(), cx)
}

pub(crate) fn key(entry: &Entry) -> String {
    if let Some(scope) = &entry.scope {
        return scope.ui_key(
            "waiting",
            &[
                &entry.repo,
                &match &entry.kind {
                    Kind::Ask { id, .. } => id.clone(),
                    Kind::Fix {
                        task,
                        round,
                        finding,
                        ..
                    } => format!("fix.{task}.{round}.{finding}"),
                    Kind::Council { task, round, .. } => format!("council.{task}.{round}"),
                },
            ],
        );
    }
    match &entry.kind {
        Kind::Ask { id, .. } => format!("waiting.ask.{id}"),
        Kind::Fix {
            task,
            round,
            finding,
            ..
        } => {
            format!(
                "overview.councilFinding.{}.{task}.{round}.{finding}",
                entry.repo
            )
        }
        Kind::Council { task, round, .. } => {
            format!("waiting.council.{}.{task}.{round}", entry.repo)
        }
    }
}

pub(crate) fn owner(entry: &Entry, cx: &App) -> Option<(String, String)> {
    if let Some(scope) = &entry.scope {
        let selected = Workspace::get(cx).session_id_in(scope);
        let workset = entry
            .worksets
            .iter()
            .find(|id| id.as_str() == selected)
            .or_else(|| entry.worksets.first())?;
        return Some((scope.workspace.clone(), workset.clone()));
    }
    if let Kind::Ask { session, .. } = &entry.kind {
        let id = session.entity_id();
        if let Some(chat) = owning_chat(entry, id, cx)
            && let Some((ws, sid)) = chat.read(cx).owner()
        {
            return Some((ws.into(), sid.into()));
        }
        if let Some(run) = session.upgrade()
            && let Some(place) = &run.read(cx).who.workset
        {
            return Some(place.clone());
        }
        if let Some(mission) = run_mission(id, cx) {
            return Some(mission);
        }
    }
    if let Kind::Council { task, round, .. } = &entry.kind
        && let Some(mission) = council_owner(&entry.repo, task, round, cx)
    {
        return Some(mission);
    }
    let w = Workspace::get(cx);
    let places = Waiting::get(cx).places(&entry.repo);
    places
        .iter()
        .find(|(ws, session)| w.id() == Some(ws) && w.session_id() == session)
        .or_else(|| places.iter().find(|(ws, _)| w.id() == Some(ws)))
        .or_else(|| places.first())
        .cloned()
}

/// Where to act on it, when its machine can be reached.
pub(crate) fn route(entry: &Entry, cx: &App) -> Option<Scope> {
    let scope = match &entry.scope {
        Some(scope) => chat::route(scope, cx),
        None => {
            let here = || Workspace::get(cx).local_id().workspace.clone();
            Some(Scope::local(
                owner(entry, cx).map_or_else(here, |(ws, _)| ws),
            ))
        }
    };
    scope.filter(Scope::is_connected)
}

fn show_doc(entry: &Entry, doc: Doc, cx: &mut App) {
    let owner = owner(entry, cx);
    let w = Workspace::get(cx);
    let scope = match (&entry.scope, &owner) {
        (Some(scope), _) => scope.clone(),
        (None, Some((ws, _))) => ScopeId::local(ws.clone()),
        (None, None) => w.local_id().clone(),
    };
    let set = owner.map_or_else(|| w.session_id_in(&scope).to_owned(), |(_, id)| id);
    chat::show_scoped(scope, set, doc, cx);
}

pub(crate) fn open(entry: &Entry, cx: &mut App) {
    if !Waiting::get(cx).entries().any(|pending| pending == entry) {
        return;
    }
    let repo = entry.repo.as_str();
    let doc = match &entry.kind {
        Kind::Ask { session, .. } => {
            let id = session.entity_id();
            if let Some(chat) = entry_chat(entry, cx) {
                chat::show_chat(&chat, cx);
                return;
            }
            if let Some(worker) = session.upgrade().filter(|s| s.read(cx).is_worker()) {
                chat::foreground_worker(worker, cx);
                return;
            }
            let Some(doc) = council_doc(id, cx) else {
                return;
            };
            doc
        }
        Kind::Fix {
            task,
            round,
            finding,
            review,
            ..
        } => {
            let scope_id = entry
                .scope
                .clone()
                .unwrap_or_else(|| Workspace::get(cx).local_id().clone());
            let scope = route(entry, cx);
            let mut shas = vec![review.head.clone()];
            if let Some(oldest) = &review.oldest {
                shas.push(oldest.clone());
            }
            let preferred = review.file.clone();
            if let Some(scope) = scope {
                let (entry, repo, task, round, finding) = (
                    entry.clone(),
                    repo.to_owned(),
                    task.clone(),
                    round.clone(),
                    finding.clone(),
                );
                let job = scope.commit_details(cx, repo.clone(), shas, CommitComparison::Range);
                kernel::spawn(cx, async move |cx| {
                    let details = job.await.ok();
                    cx.update(|cx| {
                        let doc = details
                            .and_then(|view| {
                                let file = preferred
                                    .as_deref()
                                    .and_then(|p| view.files.iter().find(|f| f.path == p))
                                    .or_else(|| view.files.first())?;
                                Some(Doc::Diff(DiffDoc {
                                    repo: repo.clone(),
                                    path: file.path.clone(),
                                    orig_path: file.orig_path.clone(),
                                    left: view.left,
                                    right: view.right,
                                }))
                            })
                            .unwrap_or_else(|| {
                                council::round_doc(
                                    &scope_id,
                                    &repo,
                                    &task,
                                    &round,
                                    Some(&finding),
                                    cx,
                                )
                            });
                        show_doc(&entry, doc, cx);
                    });
                })
                .detach();
                return;
            }
            council::round_doc(&scope_id, repo, task, round, Some(finding), cx)
        }
        Kind::Council {
            task,
            round,
            finding,
            ..
        } => {
            let scope_id = entry
                .scope
                .clone()
                .unwrap_or_else(|| Workspace::get(cx).local_id().clone());
            if let Some(scope) = chat::route(&scope_id, cx) {
                council::read(&scope, [repo, task, round], cx);
            }
            council::round_doc(&scope_id, repo, task, round, Some(finding), cx)
        }
    };
    show_doc(entry, doc, cx);
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use detached_core::council::record::{End, Event, Record, SCHEMA, Started, Subject};
    use detached_core::council::run;
    use detached_core::git::testutil::Sandbox;
    use detached_core::host::{Class, Finding, Severity};
    use detached_core::sessions;
    use gpui_kit::TestAppContext;

    use super::*;

    #[gpui_kit::test]
    fn local_council_owner_uses_round_mission(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let repo_path = sb.clone_pair("api");
        let repo = repo_path.display().to_string();
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        sb.state.add_folder(Some(ws.clone()), repo.clone()).unwrap();
        let wt = sb.path("retry").display().to_string();
        sb.git(&repo_path, &["worktree", "add", "-qb", "retry", &wt]);
        let set = sessions::adopt(&sb.state, &ws, "Retry", &[wt]).unwrap();
        let sha = sb.git(&repo_path, &["rev-parse", "HEAD"]);
        let dir = run::dir(&sb.state, &repo_path, "t1", "r1").unwrap();
        let rec = Record::create(&dir).unwrap();
        let started = Started {
            subject: Subject {
                repo: repo.clone(),
                branch: "retry".into(),
                remote: false,
                base: "main".into(),
                base_sha: sha.clone(),
                head_sha: sha,
                of: Default::default(),
            },
            mode: "review".into(),
            trusted: true,
            seats: vec![],
            prompts: BTreeMap::new(),
            cli: None,
            schema: SCHEMA,
            limits: vec![],
            priors: vec![],
            untrusted: false,
            budget: None,
            codex: false,
            ask: None,
            depth: Default::default(),
            lenses: vec![],
            session: Some(set.id.clone()),
            who: Default::default(),
        };
        rec.append(1, &Event::RunStarted(Box::new(started)))
            .unwrap();
        rec.append(
            2,
            &Event::Finding {
                participant: "f1".into(),
                id: "f1".into(),
                finding: Finding {
                    severity: Severity::Major,
                    class: Class::Correctness,
                    title: "Bug".into(),
                    body: "Details".into(),
                    fix: None,
                    file: "README.md".into(),
                    line: 1,
                    end_line: None,
                    quote: "hello".into(),
                    lenses: vec!["bugs".into()],
                },
                unverified: None,
            },
        )
        .unwrap();
        rec.append(3, &Event::RunEnded(End::Done { gate: None }))
            .unwrap();
        let Sandbox { dir: _dir, state } = sb;

        cx.update(|cx| kernel::init(Arc::new(state), cx));
        kernel::wait_until(cx, |cx| {
            Waiting::get(cx).entries().any(|e| {
                matches!(&e.kind, Kind::Council { task, round, .. } if task == "t1" && round == "r1")
            })
        });
        let got = cx.read(|cx| {
            let entry = Waiting::get(cx)
                .entries()
                .find(|e| {
                    matches!(&e.kind, Kind::Council { task, round, .. } if task == "t1" && round == "r1")
                })
                .unwrap();
            owner(entry, cx)
        });
        assert_eq!(got, Some((ws, set.id)));
        cx.update(kernel::end);
    }
}
