use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, ElementId, Entity, EntityId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
    px,
};
use kernel::calls::{CommitComparison, Machine, Scope, ScopeId};
use kernel::council::{fixes, live};
use kernel::doc::{DiffDoc, Doc};
use kernel::waiting::{Entry, Kind, Waiting};
use kernel::workspace::Workspace;

use crate::{chat, council};
use ui::theme::mono;
use ui::{self, Signal, radius, space, text, theme};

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
    let name: SharedString = machine_name(entry.scope.as_ref(), cx).into();
    let tip = name.clone();
    let signal = machine_signal(entry.scope.as_ref(), cx);
    div()
        .id(id)
        .test_support()
        .aria_label(name.clone())
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .flex()
        .flex_none()
        .min_w_0()
        .max_w(theme::control::machine_pill_max())
        .overflow_hidden()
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
        .child(div().min_w_0().truncate().child(name))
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
    };
    let checkout = checkout_name(entry, cx);
    if title.is_empty() {
        checkout
    } else {
        let title = crate::util::short_text_paths(title, Some(&entry.repo), Some(64));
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

fn show_doc(entry: &Entry, doc: Doc, cx: &mut App) {
    let owner = owner(entry, cx);
    if let (Some(scope), Some((_, workset))) = (&entry.scope, &owner) {
        chat::show_scoped(scope.clone(), workset.clone(), doc, cx);
    } else if let Some((workspace, workset)) = owner {
        chat::show_scoped(ScopeId::local(workspace), workset, doc, cx);
    } else if Workspace::get(cx).scope().id().is_local() {
        chat::show_owned(None, doc, cx);
    }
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
            let scope = if let Some(scope) = &entry.scope {
                chat::route(scope, cx)
            } else {
                let ws = owner(entry, cx)
                    .map(|(ws, _)| ws)
                    .unwrap_or_else(|| scope_id.workspace.clone());
                Some(Scope::local(ws))
            };
            let mut shas = vec![review.head.clone()];
            if let Some(oldest) = &review.oldest {
                shas.push(oldest.clone());
            }
            let preferred = review.file.clone();
            if let Some(scope) = scope.filter(Scope::is_connected) {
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
    };
    show_doc(entry, doc, cx);
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        AppContext, Context, Render, TestAppContext, VisualTestContext, Window, WindowBounds,
        WindowOptions, size as win_size,
    };

    use super::*;

    #[gpui_kit::test]
    fn machine_pill_caps_width_for_long_host_names(cx: &mut TestAppContext) {
        struct Probe;

        impl Render for Probe {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let long = "a-very-long-host-name-that-must-truncate-cleanly-without-overflowing-the-pill-1234567890";
                let entry = Entry {
                    repo: String::new(),
                    kind: Kind::Fix {
                        task: String::new(),
                        round: String::new(),
                        finding: String::new(),
                        title: String::new(),
                        review: kernel::waiting::FixReview {
                            branch: String::new(),
                            head: String::new(),
                            mergeable: true,
                            oldest: None,
                            file: None,
                        },
                    },
                    scope: Some(ScopeId {
                        machine: Machine::Host(long.into()),
                        workspace: String::new(),
                    }),
                    worksets: Vec::new(),
                };
                div().child(machine_pill("pill.machine", &entry, cx))
            }
        }

        cx.update(gpui_kit::init);
        let options = cx.update(|cx| WindowOptions {
            window_bounds: Some(WindowBounds::centered(win_size(px(400.), px(200.)), cx)),
            ..WindowOptions::default()
        });
        let (window, _) = cx
            .update(|cx| gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Probe)))
            .unwrap();
        let cx = &mut VisualTestContext::from_window(window, cx);
        let bounds = cx.update(|w, cx| {
            w.render_frame(cx);
            w.find("pill.machine").bounds()
        });
        assert!(
            bounds.size.width <= theme::control::machine_pill_max() + px(1.),
            "machine_pill must cap at machine_pill_max: {bounds:?}"
        );
    }
}
