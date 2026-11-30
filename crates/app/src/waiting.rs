use gpui_kit::{App, EntityId, Hsla};
use kernel::council::{fixes, live};
use kernel::doc::{Doc, Location};
use kernel::waiting::{Entry, Kind, Waiting};
use kernel::workspace::Workspace;

use crate::{chat, council, ui::theme};

pub(crate) fn label(entry: &Entry, cx: &App) -> (&'static str, String, Hsla) {
    let t = theme(cx);
    let (label, title, color) = match &entry.kind {
        Kind::Ask { title, question, .. } => {
            let label = if *question {
                "Agent has a question"
            } else {
                "Permission requested"
            };
            (label, title.as_str(), t.warning)
        }
        Kind::Fix { title, .. } => ("Council fix ready", title.as_str(), t.success),
        Kind::Doc { path, .. } => ("Stale doc", path.as_str(), t.warning),
    };
    let checkout = chat::label(&entry.repo, cx);
    let detail = if title.is_empty() {
        checkout
    } else {
        format!("{checkout} · {title}")
    };
    (label, detail, color)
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
            format!("overview.councilFinding.{}.{task}.{round}.{finding}", entry.repo)
        }
        Kind::Doc { path, .. } => format!("waiting.doc.{}.{path}", entry.repo),
    }
}

pub(crate) fn here(entry: &Entry, cx: &App) -> bool {
    let w = Workspace::get(cx);
    let contains = |repo: &str| {
        w.session_repos().iter().any(|r| r.path == repo)
            || Waiting::get(cx)
                .places(repo)
                .iter()
                .any(|(ws, session)| w.id() == Some(ws) && w.session_id() == session)
    };
    if let Kind::Ask { session, .. } = &entry.kind {
        let id = session.entity_id();
        if let Some((_, _, chat)) = owning_chat(id, cx) {
            return w
                .id()
                .is_some_and(|ws| chat.read(cx).owned_by(ws, w.session_id()));
        }
        if let Some(doc) = council_doc(id, cx) {
            return doc.repo().is_some_and(contains);
        }
    }
    contains(&entry.repo)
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
    let w = Workspace::get(cx);
    let places = Waiting::get(cx).places(doc.repo().unwrap_or(repo));
    let owner = places
        .iter()
        .find(|(ws, session)| w.id() == Some(ws) && w.session_id() == session)
        .or_else(|| places.iter().find(|(ws, _)| w.id() == Some(ws)))
        .or_else(|| places.first())
        .cloned();
    chat::show_owned(owner, doc, cx);
}
