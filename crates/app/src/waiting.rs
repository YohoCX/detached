use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Div, ElementId, Entity, EntityId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Role, Stateful, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
    px,
};
use kernel::calls::{Machine, ScopeId};
use kernel::council::{fixes, live};
use kernel::doc::{Doc, Location};
use kernel::waiting::{Entry, Kind, Waiting};
use kernel::workspace::Workspace;

use crate::ui::theme::mono;
use crate::ui::{self, Signal, radius, space, text, theme};
use crate::{chat, council};

pub(crate) const LOCAL_MACHINE: &str = if cfg!(target_os = "macos") {
    "Mac · local"
} else {
    "Local"
};

pub(crate) const LOCAL_FILTER: &str = if cfg!(target_os = "macos") {
    "This Mac"
} else {
    "This machine"
};

pub(crate) struct MachineFilter {
    pub machine: Option<Machine>,
    pub label: String,
    pub signal: Option<Signal>,
    pub count: usize,
}

pub(crate) fn has_remote(cx: &App) -> bool {
    !crate::remote::hosts(cx).is_empty()
}

pub(crate) fn matches_machine(entry: &Entry, filter: Option<&Machine>) -> bool {
    filter.is_none_or(|machine| match (&entry.scope, machine) {
        (None, Machine::Local) => true,
        (Some(scope), machine) => &scope.machine == machine,
        _ => false,
    })
}

pub(crate) fn machine_name(scope: Option<&ScopeId>, cx: &App) -> String {
    match scope {
        Some(scope) => match &scope.machine {
            Machine::Host(id) => crate::remote::host_for(scope, cx)
                .map(|h| h.name)
                .unwrap_or_else(|| id.clone()),
            Machine::Local => LOCAL_MACHINE.into(),
        },
        None => LOCAL_MACHINE.into(),
    }
}

pub(crate) fn machine_label(machine: &Machine, cx: &App) -> String {
    match machine {
        Machine::Local => LOCAL_FILTER.into(),
        Machine::Host(id) => crate::remote::hosts(cx)
            .into_iter()
            .find(|h| h.id == *id)
            .map(|h| h.name)
            .unwrap_or_else(|| id.clone()),
    }
}

pub(crate) fn machine_signal(scope: Option<&ScopeId>, cx: &App) -> Option<Signal> {
    let scope = scope?;
    if scope.is_local() {
        return None;
    }
    crate::remote::host_for(scope, cx).map(|h| h.signal())
}

pub(crate) fn machine_pill(id: impl Into<ElementId>, entry: &Entry, cx: &App) -> AnyElement {
    let t = theme(cx);
    let name = machine_name(entry.scope.as_ref(), cx);
    let signal = machine_signal(entry.scope.as_ref(), cx);
    div()
        .id(id)
        .test_support()
        .aria_label(name.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(space::XS)
        .h(theme::scale(px(20.)))
        .px(space::SM)
        .rounded(radius::PILL)
        .bg(t.card_inset)
        .font_family(mono(cx))
        .text_size(text::label())
        .font_weight(FontWeight::MEDIUM)
        .text_color(if signal.is_some() { t.fg } else { t.muted })
        .whitespace_nowrap()
        .when_some(signal, |d, sig| d.child(ui::signal_dot(sig, cx)))
        .child(name)
        .into_any_element()
}

pub(crate) fn machine_filters(entries: &[Entry], cx: &App) -> Vec<MachineFilter> {
    let row = |machine: Option<Machine>, label, signal| {
        let count = entries
            .iter()
            .filter(|e| matches_machine(e, machine.as_ref()))
            .count();
        MachineFilter {
            machine,
            label,
            signal,
            count,
        }
    };
    let mut rows = vec![row(None, "All machines".into(), None)];
    rows.extend(crate::remote::hosts(cx).into_iter().map(|host| {
        let signal = host.signal();
        row(Some(Machine::Host(host.id)), host.name, Some(signal))
    }));
    rows.push(row(
        Some(Machine::Local),
        LOCAL_FILTER.into(),
        Some(Signal::Neutral),
    ));
    rows
}

pub(crate) fn checkout_name(entry: &Entry, cx: &App) -> String {
    if let Some(scope) = &entry.scope {
        let name = Workspace::get(cx).name_of_in(scope, &entry.repo);
        if name == entry.repo {
            crate::util::folder_name(name).into()
        } else {
            name.into()
        }
    } else {
        chat::label(&entry.repo, cx)
    }
}

pub(crate) fn detail(entry: &Entry, cx: &App) -> String {
    let title = match &entry.kind {
        Kind::Ask { title, .. } | Kind::Fix { title, .. } => title.as_str(),
        Kind::Doc { path, .. } => path.as_str(),
    };
    let checkout = checkout_name(entry, cx);
    if title.is_empty() {
        checkout
    } else {
        format!("{checkout} · {title}")
    }
}

pub(crate) fn label(entry: &Entry, cx: &App) -> (&'static str, String, Signal) {
    let (label, signal) = match &entry.kind {
        Kind::Ask { question, .. } => (
            if *question {
                "Agent has a question"
            } else {
                "Permission requested"
            },
            Signal::Wait,
        ),
        Kind::Fix { .. } => ("Council fix ready", Signal::Ready),
        Kind::Doc { .. } => ("Stale doc", Signal::Wait),
    };
    let detail = detail(entry, cx);
    let detail = match entry.scope.as_ref() {
        Some(scope) if !scope.is_local() => {
            format!("{} · {detail}", machine_name(Some(scope), cx))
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

pub(crate) fn repo_key(entry: &Entry) -> String {
    entry.scope.as_ref().map_or_else(
        || entry.repo.clone(),
        |scope| scope.ui_key("waiting.repo", &[&entry.repo]),
    )
}

pub(crate) fn groups<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> Vec<Vec<&'a Entry>> {
    let mut cards = Vec::new();
    let mut docs: Vec<Vec<_>> = Vec::new();
    let mut by_repo = HashMap::new();
    for entry in entries {
        if let Kind::Doc { details, .. } = &entry.kind {
            let i = *by_repo.entry(repo_key(entry)).or_insert_with(|| {
                docs.push(Vec::new());
                docs.len() - 1
            });
            docs[i].push((details.newer, entry));
        } else {
            cards.push(vec![entry]);
        }
    }
    cards.extend(docs.into_iter().map(|mut group| {
        group.sort_by_key(|(newer, _)| Reverse(*newer));
        group.into_iter().map(|(_, entry)| entry).collect()
    }));
    cards
}

#[derive(Clone, Copy)]
pub(crate) enum Row<'a> {
    Card(&'a Entry),
    More {
        lead: &'a Entry,
        extra: usize,
        expanded: bool,
    },
}

impl<'a> Row<'a> {
    pub fn entry(self) -> &'a Entry {
        match self {
            Self::Card(entry) | Self::More { lead: entry, .. } => entry,
        }
    }

    pub fn key(self) -> String {
        match self {
            Self::Card(entry) => key(entry),
            Self::More { lead, .. } => format!("waiting.more.{}", repo_key(lead)),
        }
    }
}

pub(crate) fn rows<'a, 'g>(
    group: &'g [&'a Entry],
    expanded: &HashSet<String>,
) -> impl Iterator<Item = Row<'a>> + use<'a, 'g> {
    let lead = group[0];
    let rest = &group[1..];
    let opened = !rest.is_empty() && expanded.contains(&repo_key(lead));
    std::iter::once(Row::Card(lead))
        .chain((!rest.is_empty()).then_some(Row::More {
            lead,
            extra: rest.len(),
            expanded: opened,
        }))
        .chain(
            opened
                .then_some(rest)
                .into_iter()
                .flatten()
                .copied()
                .map(Row::Card),
        )
}

pub(crate) fn doc_toggle(
    id: impl Into<ElementId>,
    extra: usize,
    expanded: bool,
    selected: bool,
    cx: &App,
) -> Stateful<Div> {
    let t = theme(cx);
    let label = if expanded {
        "Show fewer".into()
    } else if extra == 1 {
        "+1 stale doc".into()
    } else {
        format!("+{extra} stale docs")
    };
    ui::row(id, selected, cx)
        .role(Role::Button)
        .aria_label(label.clone())
        .aria_expanded(expanded)
        .aria_selected(selected)
        .focus_visible(|s| s.bg(t.active_bg).shadow(vec![ui::marker(cx)]))
        .cursor_pointer()
        .flex_none()
        .w_full()
        .px(space::XL)
        .py(space::SM)
        .text_size(text::small())
        .text_color(t.muted)
        .child(label)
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
                    Kind::Doc { path, .. } => path.clone(),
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
        return w.scope().id() == scope
            && scope.workspace == workspace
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
        let workset = entry
            .worksets
            .iter()
            .find(|id| id.as_str() == selected)
            .or_else(|| entry.worksets.first())?;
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
            let scope = entry
                .scope
                .as_ref()
                .unwrap_or_else(|| Workspace::get(cx).local_id())
                .clone();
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

#[cfg(test)]
mod tests {
    use super::*;
    use kernel::waiting::DocDetails;

    #[test]
    fn stale_docs_at_the_same_checkout_path_are_grouped_by_scope() {
        let scope = |host: &str, workspace: &str| ScopeId {
            machine: Machine::Host(host.into()),
            workspace: workspace.into(),
        };
        let doc = |scope, path: &str, newer| Entry {
            repo: "/work/api".into(),
            kind: Kind::Doc {
                path: path.into(),
                title: path.into(),
                details: DocDetails {
                    covers: vec![],
                    newer,
                    latest: String::new(),
                },
            },
            scope,
            worksets: vec![],
        };
        let local = doc(None, "docs/a.md", 2);
        let home = doc(Some(scope("home", "main")), "docs/a.md", 1);
        let office = doc(Some(scope("office", "main")), "docs/a.md", 3);
        let home_lead = doc(Some(scope("home", "main")), "docs/b.md", 4);
        let other_workspace = doc(Some(scope("home", "other")), "docs/a.md", 5);
        assert_eq!(
            groups([&local, &home, &office, &home_lead, &other_workspace]),
            vec![
                vec![&local],
                vec![&home_lead, &home],
                vec![&office],
                vec![&other_workspace],
            ]
        );
    }
}
