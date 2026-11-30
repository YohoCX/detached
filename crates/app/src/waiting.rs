use gpui_kit::{App, EntityId};
use kernel::council::{fixes, live};
use kernel::doc::{Doc, Location};
use kernel::waiting::{Entry, Kind, Waiting};
use kernel::workspace::Workspace;

use crate::{chat, council, ui::Signal};

pub(crate) fn label(entry: &Entry, cx: &App) -> (&'static str, String, Signal) {
    let (label, title, signal) = match &entry.kind {
        Kind::Ask {
            title, question, ..
        } => {
            let label = if *question {
                "Agent has a question"
            } else {
                "Permission requested"
            };
            (label, title.as_str(), Signal::Wait)
        }
        Kind::Fix { title, .. } => ("Council fix ready", title.as_str(), Signal::Ready),
        Kind::Doc { path, .. } => ("Stale doc", path.as_str(), Signal::Wait),
    };
    let checkout = chat::label(&entry.repo, cx);
    let detail = if title.is_empty() {
        checkout
    } else {
        format!("{checkout} · {title}")
    };
    (label, detail, signal)
}

pub(crate) fn key(entry: &Entry) -> String {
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
        Kind::Doc { path, .. } => format!("waiting.doc.{}.{path}", entry.repo),
    }
}

pub(crate) fn here(entry: &Entry, cx: &App) -> bool {
    let w = Workspace::get(cx);
    w.id()
        .is_some_and(|ws| in_session(entry, ws, w.session_id(), cx))
}

pub(crate) fn in_session(entry: &Entry, workspace: &str, session_id: &str, cx: &App) -> bool {
    let w = Workspace::get(cx);
    let contains = |repo: &str| {
        (w.id() == Some(workspace)
            && w.session_id() == session_id
            && w.session_repos().iter().any(|r| r.path == repo))
            || Waiting::get(cx)
                .places(repo)
                .iter()
                .any(|(ws, session)| ws == workspace && session == session_id)
    };
    if let Kind::Ask { session, .. } = &entry.kind {
        let id = session.entity_id();
        if let Some((_, _, chat)) = owning_chat(id, cx) {
            return chat.read(cx).owned_by(workspace, session_id);
        }
        if let Some(run) = session.upgrade()
            && let Some((ws, sid)) = &run.read(cx).who.workset
        {
            return ws == workspace && sid == session_id;
        }
        if let Some(doc) = council_doc(id, cx) {
            return doc.repo().is_some_and(contains);
        }
    }
    contains(&entry.repo)
}

pub(crate) fn owner(entry: &Entry, cx: &App) -> Option<(String, String)> {
    let repo = if let Kind::Ask { session, .. } = &entry.kind {
        let id = session.entity_id();
        if let Some((_, _, chat)) = owning_chat(id, cx)
            && let Some((ws, sid)) = chat.read(cx).owner()
        {
            return Some((ws.into(), sid.into()));
        }
        if let Some(run) = session.upgrade()
            && let Some(place) = &run.read(cx).who.workset
        {
            return Some(place.clone());
        }
        council_doc(id, cx)
            .and_then(|doc| doc.repo().map(String::from))
            .unwrap_or_else(|| entry.repo.clone())
    } else {
        entry.repo.clone()
    };
    let w = Workspace::get(cx);
    let places = Waiting::get(cx).places(&repo);
    places
        .iter()
        .find(|(ws, session)| w.id() == Some(ws) && w.session_id() == session)
        .or_else(|| places.iter().find(|(ws, _)| w.id() == Some(ws)))
        .or_else(|| places.first())
        .cloned()
}

fn owning_chat(id: EntityId, cx: &App) -> Option<(String, u32, gpui_kit::Entity<chat::Chat>)> {
    chat::open(cx)
        .into_iter()
        .find(|(.., chat)| chat.read(cx).sessions.iter().any(|s| s.entity_id() == id))
}

fn council_doc(id: EntityId, cx: &App) -> Option<Doc> {
    for council in live::all(cx) {
        let council = council.read(cx);
        if council
            .live
            .iter()
            .any(|p| p.session.as_ref().is_some_and(|s| s.entity_id() == id))
        {
            return Some(Doc::Council {
                repo: council.repo.clone(),
                task: council.task.clone(),
                round: council.run.clone(),
            });
        }
    }
    fixes::all(cx).find_map(|fix| {
        let fix = fix.read(cx);
        let session = fix.session.as_ref()?;
        (session.entity_id() == id).then(|| Doc::Council {
            repo: fix.repo.clone(),
            task: fix.task.clone(),
            round: fix.run.clone(),
        })
    })
}

pub(crate) fn open(entry: &Entry, cx: &mut App) {
    if !Waiting::get(cx).entries().any(|pending| pending == entry) {
        return;
    }
    let repo = entry.repo.as_str();
    let doc = match &entry.kind {
        Kind::Ask { session, .. } => {
            let id = session.entity_id();
            if let Some((repo, n, _)) = owning_chat(id, cx) {
                chat::foreground(repo, n, cx);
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
        } => council::round_doc(repo, task, round, Some(finding), cx),
        Kind::Doc { path, .. } => Doc::File(Location {
            repo: repo.into(),
            path: path.clone(),
            line: None,
            rev: None,
            doc: None,
        }),
    };
    chat::show_owned(owner(entry, cx), doc, cx);
}
