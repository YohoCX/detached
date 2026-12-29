//! What other verticals call on `waiting`.

use gpui_kit::{App, Entity, Window};
use kernel::calls::{CommitComparison, Scope, ScopeId};
use kernel::doc::{DiffDoc, Doc};
pub(crate) use kernel::waiting::asks_in;
use kernel::waiting::{Entry, Kind, Waiting, council_doc, missions, owning_chat};
use kernel::workspace::Workspace;
use kit::Tone;

use crate::remote::machine_name;
use crate::window::{self, Since};
use crate::{chat, council};

pub(crate) fn checkout_name(entry: &Entry, cx: &App) -> String {
    let scope = scope_of(entry, cx);
    chat::label_in(&scope, &entry.repo, cx)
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

/// The mission to open it in: the one at hand when it belongs there.
pub(crate) fn owner(entry: &Entry, cx: &App) -> Option<(String, String)> {
    let w = Workspace::get(cx);
    let places = missions(entry, cx);
    let at_hand = |(ws, id): &&(String, String)| match &entry.scope {
        Some(scope) => w.session_id_in(scope) == id,
        None => w.id() == Some(ws) && w.session_id() == id,
    };
    (places.iter().find(at_hand))
        .or_else(|| places.iter().find(|(ws, _)| w.id() == Some(ws)))
        .or_else(|| places.first())
        .cloned()
}

fn scope_of(entry: &Entry, cx: &App) -> ScopeId {
    entry
        .scope
        .clone()
        .unwrap_or_else(|| match owner(entry, cx) {
            Some((ws, _)) => ScopeId::local(ws),
            None => Workspace::get(cx).local_id().clone(),
        })
}

/// Where to act on it, when its machine can be reached.
pub(crate) fn route(entry: &Entry, cx: &App) -> Option<Scope> {
    chat::route(&scope_of(entry, cx), cx).filter(Scope::is_connected)
}

fn show_doc(entry: &Entry, doc: Doc, cx: &mut App) {
    let scope = scope_of(entry, cx);
    let set = owner(entry, cx).map_or_else(
        || Workspace::get(cx).session_id_in(&scope).to_owned(),
        |(_, id)| id,
    );
    chat::show_scoped(scope, set, doc, cx);
}

#[derive(Default)]
struct OpenSeq(u64);

pub(crate) fn open(entry: &Entry, window: Option<&Window>, cx: &mut App) {
    if !Waiting::get(cx).entries().any(|pending| pending == entry) {
        return;
    }
    let seq = {
        let state = kernel::own::own::<OpenSeq>(cx);
        state.0 += 1;
        state.0
    };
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
            ..
        } => {
            let scope_id = scope_of(entry, cx);
            if let Some(scope) = route(entry, cx) {
                open_fix(entry, &scope_id, &scope, seq, window, cx);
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
            let scope_id = scope_of(entry, cx);
            if let Some(scope) = chat::route(&scope_id, cx) {
                council::read(&scope, [repo, task, round], cx);
            }
            council::round_doc(&scope_id, repo, task, round, Some(finding), cx)
        }
    };
    show_doc(entry, doc, cx);
}

fn open_fix(
    entry: &Entry,
    scope_id: &ScopeId,
    scope: &Scope,
    seq: u64,
    window: Option<&Window>,
    cx: &mut App,
) {
    let Kind::Fix {
        task,
        round,
        finding,
        review,
        ..
    } = &entry.kind
    else {
        return;
    };
    let mut shas = vec![review.head.clone()];
    if let Some(oldest) = &review.oldest {
        shas.push(oldest.clone());
    }
    let preferred = review.file.clone();
    let since = match window {
        Some(window) => Since::now(window, cx),
        None => Since::in_app(cx),
    };
    let target = window
        .map(|w| w.window_handle())
        .or_else(|| window::main_window(cx));
    let (entry, scope_id, repo, task, round, finding) = (
        entry.clone(),
        scope_id.clone(),
        entry.repo.clone(),
        task.clone(),
        round.clone(),
        finding.clone(),
    );
    let job = scope.commit_details(cx, repo.clone(), shas, CommitComparison::Range);
    kernel::spawn(cx, async move |cx| {
        let details = job.await.ok();
        cx.update(|cx| {
            let Some(target) = target else { return };
            _ = target.update(cx, |_, window, cx| {
                if !since.here(window, cx)
                    || kernel::own::own::<OpenSeq>(cx).0 != seq
                    || !Waiting::get(cx).entries().any(|pending| pending == &entry)
                {
                    return;
                }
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
                        council::round_doc(&scope_id, &repo, &task, &round, Some(&finding), cx)
                    });
                show_doc(&entry, doc, cx);
            });
        });
    })
    .detach();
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
        assert_eq!(got, Some((ws.clone(), set.id.clone())));
        let scratch = sessions::chat_root(&cx.read(|cx| kernel::core(cx).clone()), &ws, &set.id)
            .unwrap()
            .join("chat-12345678")
            .display()
            .to_string();
        cx.update(|cx| {
            let scope = Scope::remote("linux".into(), "remote-ws".into(), || {
                std::future::pending::<detached_core::error::Result<kernel::calls::Pipe>>()
            });
            Workspace::global(cx).update(cx, |w, cx| w.open_scope(scope, cx));
        });
        cx.read(|cx| {
            let entry = Waiting::get(cx)
                .entries()
                .find(|e| {
                    matches!(&e.kind, Kind::Council { task, round, .. } if task == "t1" && round == "r1")
                })
                .unwrap();
            assert_eq!(checkout_name(entry, cx), "api");
            let mut scratch_entry = entry.clone();
            scratch_entry.repo = scratch.clone();
            assert_eq!(checkout_name(&scratch_entry, cx), "Retry");
        });
        cx.update(kernel::end);
    }
}
