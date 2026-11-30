use gpui_kit::{App, EntityId};
use kernel::calls::Machine;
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
    let checkout = if let Some(scope) = &entry.scope {
        let name = Workspace::get(cx).name_of_in(scope, &entry.repo);
        if name == entry.repo {
            crate::util::folder_name(name).into()
        } else {
            name.into()
        }
    } else {
        chat::label(&entry.repo, cx)
    };
    let detail = if title.is_empty() {
        checkout
    } else {
        format!("{checkout} · {title}")
    };
    let detail = match entry.scope.as_ref().map(|id| &id.machine) {
        Some(Machine::Host(host)) => format!("{host} · {detail}"),
        _ => detail,
    };
    (label, detail, signal)
}

pub(crate) fn repo_key(entry: &Entry) -> String {
    entry.scope.as_ref().map_or_else(
        || entry.repo.clone(),
        |scope| scope.ui_key("waiting.repo", &[&entry.repo]),
    )
}

pub(crate) fn key(entry: &Entry) -> String {
    if let Some(scope) = &entry.scope {
        return scope.ui_key("waiting", &[&entry.repo, &match &entry.kind {
            Kind::Ask { id, .. } => id.clone(),
            Kind::Fix { task, round, finding, .. } => format!("fix.{task}.{round}.{finding}"),
            Kind::Doc { path, .. } => path.clone(),
        }]);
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
    if let Some(scope) = &entry.scope {
        return w.scope().id() == scope && scope.workspace == workspace
            && entry.worksets.iter().any(|id| id == session_id);
    }
    if !w.scope().id().is_local() {
        return false;
    }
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
        if let Some(chat) = owning_chat(entry, id, cx) {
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
    if let Some(scope) = &entry.scope {
        let selected = Workspace::get(cx).session_id_in(scope);
        let workset = entry.worksets.iter().find(|id| id.as_str() == selected).or_else(|| entry.worksets.first())?;
        return Some((scope.workspace.clone(), workset.clone()));
    }
    let repo = if let Kind::Ask { session, .. } = &entry.kind {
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

fn owning_chat(entry: &Entry, id: EntityId, cx: &App) -> Option<gpui_kit::Entity<chat::Chat>> {
    let owns = |chat: &&gpui_kit::Entity<chat::Chat>| {
        chat.read(cx).sessions.iter().any(|s| s.entity_id() == id)
    };
    if let Some(scope) = &entry.scope {
        kernel::chat::all(scope, cx).find(owns).cloned()
    } else {
        kernel::chat::locals(cx).find(owns).cloned()
    }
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
            if let Some(chat) = owning_chat(entry, id, cx) {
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
            let scope = entry.scope.as_ref().unwrap_or_else(|| Workspace::get(cx).local_id()).clone();
            council::round_doc(&scope, repo, task, round, Some(finding), cx)
        }
        Kind::Doc { path, .. } => Doc::File(Location {
            repo: repo.into(),
            path: path.clone(),
            line: None,
            rev: None,
            doc: None,
        }),
    };
    let owner = owner(entry, cx);
    if let (Some(scope), Some((_, workset))) = (&entry.scope, &owner) {
        chat::show_scoped(scope.clone(), workset.clone(), doc, cx);
    } else if let Some((workspace, workset)) = owner {
        chat::show_scoped(kernel::calls::ScopeId::local(workspace), workset, doc, cx);
    } else if Workspace::get(cx).scope().id().is_local() {
        chat::show_owned(None, doc, cx);
    }
}
