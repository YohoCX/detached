//! Palette sections, row assembly, selection movement and item dispatch.

use gpui_kit::{App, Context, ScrollStrategy, Window};
use kernel::doc::Doc;
use kernel::waiting::Waiting;
use kernel::workspace::Workspace;

use super::{Item, Mode, Palette, Row, Search, close, hits};
use crate::actions::{self, Group};
use crate::{dock, files, repos};

impl Palette {
    pub(super) fn sections(&self, window: &Window, cx: &App) -> Vec<(&'static str, Vec<Item>)> {
        let all_actions: Vec<Item> = actions::all_in(Some(window), cx)
            .into_iter()
            .map(|(a, off)| Item::Action(a, off))
            .collect();
        match self.mode {
            Some(Mode::Vcs) => {
                let vcs: Vec<Item> = all_actions
                    .into_iter()
                    .filter(|i| matches!(i, Item::Action(a, _) if a.group == Group::Vcs && a.id != "vcs.popup"))
                    .collect();
                let sync: Vec<Item> = vcs
                    .iter()
                    .filter(|i| {
                        matches!(
                            i,
                            Item::Action(a, _)
                                if matches!(
                                    a.id,
                                    "vcs.update"
                                        | "vcs.fetch"
                                        | "vcs.fetchAll"
                                        | "vcs.pullAll"
                                        | "vcs.prune"
                                        | "vcs.pruneAll"
                                )
                        )
                    })
                    .cloned()
                    .collect();
                let branches: Vec<Item> = vcs
                    .iter()
                    .filter(|i| {
                        matches!(
                            i,
                            Item::Action(a, _)
                                if matches!(a.id, "vcs.checkout" | "vcs.newBranch" | "vcs.deleteBranch")
                        )
                    })
                    .cloned()
                    .collect();
                let history: Vec<Item> = vcs
                    .iter()
                    .filter(|i| {
                        matches!(
                            i,
                            Item::Action(a, _)
                                if matches!(a.id, "vcs.fileHistory" | "vcs.lineHistory" | "mr.create" | "pipeline.run")
                                    || a.id.starts_with("review.")
                        )
                    })
                    .cloned()
                    .collect();
                vec![
                    ("All", vcs),
                    ("Sync", sync),
                    ("Branches", branches),
                    ("History & Forge", history),
                ]
            }
            Some(Mode::Action) => {
                let mut apps: Vec<Item> = crate::panel::tools(cx)
                    .into_iter()
                    .map(|app| Item::DockApp {
                        title: app.title,
                        name: app.name,
                        action: app.action,
                    })
                    .collect();
                apps.push(Item::DockApp {
                    title: "Terminal",
                    name: "terminal",
                    action: Some("panel.terminal"),
                });
                let all = all_actions.clone();
                let view = all_actions
                    .iter()
                    .filter(|i| matches!(i, Item::Action(a, _) if a.group == Group::View))
                    .cloned()
                    .collect();
                let git = all_actions
                    .iter()
                    .filter(|i| {
                        matches!(
                            i,
                            Item::Action(a, _) if matches!(a.group, Group::Vcs | Group::Diff)
                        )
                    })
                    .cloned()
                    .collect();
                let nav = all_actions
                    .iter()
                    .filter(|i| {
                        matches!(
                            i,
                            Item::Action(a, _) if matches!(a.group, Group::Navigate | Group::Search)
                        )
                    })
                    .cloned()
                    .collect();
                let plugins: Vec<Item> = all_actions
                    .iter()
                    .filter(|i| matches!(i, Item::Action(a, _) if a.group == Group::Plugins))
                    .cloned()
                    .collect();
                let mut sections = vec![
                    ("All", all),
                    ("Apps", apps),
                    ("View", view),
                    ("Git", git),
                    ("Navigate", nav),
                ];
                if !plugins.is_empty() {
                    sections.push(("Plugins", plugins));
                }
                sections
            }
            _ => vec![],
        }
    }

    pub(super) fn step_section(&mut self, delta: isize, window: &Window, cx: &mut Context<Self>) {
        let count = self.sections(window, cx).len();
        if count <= 1 {
            return;
        }
        self.section = (self.section as isize + delta).rem_euclid(count as isize) as usize;
        self.sel = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.search_ext_docs(cx);
        cx.notify();
    }

    pub(super) fn rows(&self, window: &Window, cx: &App) -> Vec<Row> {
        let query = self.input.read(cx).value();
        let actions = |vcs: bool| {
            let all: Vec<Item> = actions::all_in(Some(window), cx)
                .into_iter()
                .filter(|(a, _)| !vcs || a.group == Group::Vcs && a.id != "vcs.popup")
                .map(|(a, off)| Item::Action(a, off))
                .collect();
            hits(&all, &query)
        };
        match self.mode {
            Some(Mode::File) if !query.is_empty() => self.files.clone(),
            Some(Mode::File | Mode::Recent) => hits(&self.recent, &query),
            Some(Mode::Action | Mode::Vcs) => {
                let sections = self.sections(window, cx);
                let items = sections
                    .get(self.section)
                    .or_else(|| sections.first())
                    .map(|(_, items)| items.as_slice())
                    .unwrap_or(&[]);
                let mut rows = hits(items, &query);
                if self.mode == Some(Mode::Action) && self.section == 0 && !query.trim().is_empty()
                {
                    self.append_ext_docs(&mut rows);
                }
                rows
            }
            Some(Mode::Everywhere) if !query.is_empty() => {
                let branches = hits(&self.branches, &query).into_iter().take(10);
                let actions = actions(false).into_iter().take(10);
                let mut rows: Vec<Row> = self
                    .files
                    .iter()
                    .cloned()
                    .chain(branches)
                    .chain(actions)
                    .collect();
                self.append_ext_docs(&mut rows);
                rows
            }
            Some(Mode::Tabs) => {
                let items: Vec<_> = crate::dock::focused_tabs(cx)
                    .0
                    .into_iter()
                    .map(|(id, title)| Item::Tab(title, id))
                    .collect();
                hits(&items, &query)
            }
            Some(Mode::Checkout(_, writable)) => {
                let items: Vec<_> = Workspace::get(cx)
                    .session_repos()
                    .iter()
                    .filter(|repo| !writable || !repo.read_only)
                    .map(|repo| Item::Checkout {
                        name: repo.name.clone(),
                        path: repo.path.clone(),
                    })
                    .collect();
                hits(&items, &query)
            }
            Some(Mode::Session) => {
                let w = Workspace::get(cx);
                if let Some(id) = history_session(cx) {
                    return session_hits(&chat_items(id, cx), query.trim(), cx);
                }
                if let Some(mr) = &self.mr {
                    let Some(ids) = &mr.matches else {
                        return vec![];
                    };
                    let items: Vec<_> = w
                        .sessions()
                        .iter()
                        .filter(|s| (s.listed() || s.archived.is_some()) && ids.contains(&s.id))
                        .map(session_item)
                        .collect();
                    if !items.is_empty() {
                        return hits(&items, "");
                    }
                    return new_session(query.trim(), cx);
                }
                let query = query.trim();
                let waiting = Waiting::get(cx);
                let entries = waiting
                    .entries()
                    .filter(|entry| {
                        entry.scope.as_ref().map_or_else(
                            || {
                                w.scope().id().is_local()
                                    && crate::waiting::owner(entry, cx)
                                        .is_some_and(|(ws, _)| ws == w.scope().id().workspace)
                            },
                            |scope| scope == w.scope().id(),
                        )
                    })
                    .map(|entry| {
                        let (label, detail, _) = crate::waiting::label(entry, cx);
                        Item::Waiting(format!("{label} · {detail}"), entry.clone())
                    })
                    .collect::<Vec<_>>();
                let mut rows = hits(&entries, query);
                let has_ask = |session: &str, repo: &str, n| {
                    kernel::chat::find(w.scope().id(), session, repo, n, cx).is_some_and(|chat| {
                        chat.read(cx)
                            .sessions
                            .iter()
                            .any(|s| waiting.has_ask(s.entity_id()))
                    })
                };
                let recent = if query.is_empty() {
                    dock::recent_tabs(cx)
                } else {
                    vec![]
                };
                let tabs: Vec<_> = recent
                    .iter()
                    .filter(|tab| match &tab.doc {
                        Doc::Chat { repo, n } => !has_ask(&tab.session, repo, *n),
                        _ => true,
                    })
                    .cloned()
                    .map(|mut tab| {
                        if let Doc::Chat { repo, n } = &tab.doc
                            && let Some(chat) =
                                kernel::chat::find(w.scope().id(), &tab.session, repo, *n, cx)
                            && let Some(title) =
                                chat.read(cx).topic(cx).and_then(|t| t.lines().next())
                        {
                            tab.title = title.to_owned();
                        }
                        Item::Recent(tab)
                    })
                    .collect();
                rows.extend(hits(&tabs, ""));
                let mut items = vec![Item::Session(
                    detached_core::sessions::MAIN.into(),
                    "Main checkouts".into(),
                )];
                items.extend(
                    w.sessions()
                        .iter()
                        .filter(|s| s.visible())
                        .map(session_item),
                );
                items.extend(
                    dock::switchable_tabs(cx, query.is_empty())
                        .into_iter()
                        .map(|(id, title)| Item::Tab(title, id)),
                );
                for id in std::iter::once(detached_core::sessions::MAIN).chain(
                    w.sessions()
                        .iter()
                        .filter(|s| s.visible())
                        .map(|s| s.id.as_str()),
                ) {
                    items.extend(chat_items(id, cx).into_iter().filter(|item| {
                        let Item::Chat(_, _, c) = item else {
                            return false;
                        };
                        !query.is_empty()
                            || c.past_only
                            || (c.worker.is_some() && c.tab.chat.is_none())
                            || !(has_ask(id, &c.tab.repo, c.tab.n)
                                || recent.iter().any(|tab| {
                                    tab.session == id
                                        && matches!(&tab.doc, Doc::Chat { repo, n }
                                    if repo == &c.tab.repo && *n == c.tab.n)
                                }))
                    }));
                }
                items.extend(
                    w.sessions()
                        .iter()
                        .filter(|s| s.archived.is_some())
                        .map(session_item),
                );
                items.extend(
                    [
                        "mission.new",
                        "session.new",
                        "session.addRepo",
                        "session.archive",
                    ]
                    .into_iter()
                    .filter(|id| {
                        *id != "session.addRepo" || w.session_id() != detached_core::sessions::MAIN
                    })
                    .filter_map(|id| actions::find(id).map(|a| Item::Action(*a, None)))
                    // An untitled mission's chat already reads "New mission"; one row is enough.
                    .filter(|a| {
                        let shown = |t: &str| t == a.text();
                        !rows.iter().any(|r| shown(r.item.text()))
                            && !items.iter().any(|i| shown(i.text()))
                    })
                    .collect::<Vec<_>>(),
                );
                rows.extend(session_hits(&items, query, cx));
                if rows.is_empty() {
                    new_session(query, cx)
                } else {
                    rows
                }
            }
            Some(Mode::Everywhere) | None => vec![],
        }
    }

    pub(super) fn step(&mut self, by: isize, window: &Window, cx: &mut Context<Self>) {
        let rows = self.rows(window, cx);
        let n = rows.len();
        if n == 0 {
            return;
        }
        let dir = if by < 0 { -1isize } else { 1 };
        let steps = by.unsigned_abs().max(1);
        let mut cur = resolve_sel(&rows, self.sel);
        for _ in 0..steps {
            for _ in 0..n {
                cur = (cur as isize + dir).rem_euclid(n as isize) as usize;
                if rows[cur].item.selectable() {
                    break;
                }
            }
        }
        self.sel = cur;
        self.history_selection = None;
        self.scroll
            .scroll_to_item(self.sel, ScrollStrategy::Nearest);
        cx.notify();
    }

    pub(super) fn choose(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows(window, cx);
        let Some(row) = rows.into_iter().nth(i).filter(|r| r.item.selectable()) else {
            return;
        };
        self.choose_item(row.item, window, cx);
    }

    pub(super) fn choose_item(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        if Workspace::get(cx).scope().id() != &self.scope {
            return;
        }
        if matches!(&item, Item::Action(_, Some(_))) {
            self.input.update(cx, |input, cx| input.focus(window, cx));
            cx.notify();
            return;
        }
        let checkout = cx.global_mut::<Search>().checkout.take();
        let return_focus = self.return_focus.take();
        close(cx);
        match item {
            Item::Checkout { path, .. } => {
                if let Some(run) = checkout {
                    run(path, window, cx);
                }
            }
            Item::File(loc)
                if matches!(self.mode, Some(Mode::File | Mode::Recent))
                    && (self.mode == Some(Mode::Recent)
                        || self.input.read(cx).value().is_empty()) =>
            {
                let w = Workspace::get(cx);
                let session = w.session_id().to_owned();
                let scope = self.scope.clone();
                let ready = w.scope().available_files(cx, vec![loc.clone()]);
                kernel::spawn(cx, async move |cx| {
                    let ready = ready.await;
                    cx.update(|cx| {
                        let w = Workspace::get(cx);
                        if w.scope().id() != &scope || w.session_id() != session {
                            return;
                        }
                        let error = match ready {
                            Ok(files)
                                if !files.is_empty()
                                    && w.session_repos().iter().any(|r| r.path == loc.repo) =>
                            {
                                files::open(cx, loc);
                                return;
                            }
                            Ok(_) => "The recent file is outside the current session.".into(),
                            Err(error) => error.to_string(),
                        };
                        kernel::activity::say(error, true, cx);
                    });
                })
                .detach();
            }
            Item::File(loc) => files::open(cx, loc),
            Item::Action(a, _) if a.id == "hints.open" => {
                crate::shell::show_labels_after_palette(window, cx);
            }
            Item::Action(a, _) => {
                actions::dispatch(window, cx, a.id);
                if cx.global::<Search>().mode.is_some() {
                    self.return_focus = return_focus;
                }
            }
            Item::DockApp { name, .. } => dock::open(name, window, cx),
            Item::Session(id, _) => crate::sessions::resume(&id, window, cx),
            Item::Archived(id, _) => {
                let w = Workspace::get(cx);
                if let Some(set) = w
                    .sessions()
                    .iter()
                    .find(|s| s.id == id && s.archived.is_some())
                    .cloned()
                {
                    let scope = w.scope().clone();
                    crate::sessions::provision::resume(scope, set, window, cx);
                }
            }
            Item::Tab(_, id) => dock::select_tab(id, window, cx),
            Item::Recent(tab) => {
                if matches!(tab.doc, Doc::Chat { .. }) {
                    crate::sessions::set_expanded(&tab.session, true, cx);
                }
                crate::shell::enter_session(window, cx);
                let w = Workspace::get(cx);
                if w.session_id() == tab.session {
                    dock::select_tab(tab.panel, window, cx);
                } else if w.id().is_some() {
                    let scope = w.scope().id().clone();
                    Workspace::global(cx).update(cx, |w, cx| {
                        w.show_in_scope(scope, tab.session, tab.doc, true, cx)
                    });
                }
            }
            Item::NewSession { name, .. } => {
                crate::sessions::provision::new_named(&name, window, cx)
            }
            Item::Chat(_, _, chat) => {
                if let Some((_, id)) = &chat.tab.owner {
                    crate::sessions::set_expanded(id, true, cx);
                }
                crate::shell::enter_session(window, cx);
                chat.open(cx);
            }
            Item::Waiting(_, entry) => {
                if let Some((_, id)) = crate::waiting::owner(&entry, cx) {
                    crate::sessions::set_expanded(&id, true, cx);
                }
                crate::waiting::open(&entry, cx);
            }
            Item::Branch { repo, target, .. } => {
                repos::checkout(cx, &repo, target).detach();
            }
            Item::ExternalDoc(hit) => {
                crate::plugins::open_ext_doc(hit, window, cx);
            }
            Item::SectionHeader(_) | Item::ExternalDocError(_) => {}
        }
    }
}

pub(super) fn resolve_sel(rows: &[Row], sel: usize) -> usize {
    if rows.get(sel).is_some_and(|r| r.item.selectable()) {
        return sel;
    }
    rows.iter()
        .enumerate()
        .skip(sel)
        .chain(rows.iter().enumerate().take(sel))
        .find_map(|(i, r)| r.item.selectable().then_some(i))
        .unwrap_or(0)
}

fn session_hits(items: &[Item], query: &str, cx: &App) -> Vec<Row> {
    let mut rows = hits(items, query);
    if query.is_empty() {
        return rows;
    }
    let found: std::collections::HashSet<_> = rows
        .iter()
        .filter_map(|r| match &r.item {
            Item::Chat(_, _, c) => Some(std::rc::Rc::as_ptr(c)),
            _ => None,
        })
        .collect();
    let query = query.to_lowercase();
    let contains = |s: &str| s.to_lowercase().contains(&query);
    for item in items {
        let Item::Chat(_, owner, chat) = item else {
            continue;
        };
        if found.contains(&std::rc::Rc::as_ptr(chat)) {
            continue;
        }
        let matches = contains(owner)
            || contains(&chat.tab.place)
            || chat.tab.chat.as_ref().is_some_and(|entity| {
                let c = entity.read(cx);
                c.queued(cx).iter().any(|text| contains(text))
                    || c.feed(cx).any(|(_, item)| match item {
                        kernel::session::Item::User(text) | kernel::session::Item::Text(text) => {
                            contains(text)
                        }
                        _ => false,
                    })
            });
        if matches {
            rows.push(Row {
                item: item.clone(),
                indices: vec![],
            });
        }
    }
    rows
}

pub(super) fn history_session(cx: &App) -> Option<&str> {
    let search = cx.global::<Search>();
    search
        .chat_session
        .as_ref()
        .filter(|(scope, _)| {
            search.mode == Some(Mode::Session) && scope == Workspace::get(cx).scope().id()
        })
        .map(|(_, id)| id.as_str())
}

pub(super) fn session_name<'a>(id: &str, w: &'a Workspace) -> &'a str {
    w.sessions()
        .iter()
        .find(|s| s.id == id)
        .map_or("Main checkouts", |s| &s.name)
}

fn chat_items(id: &str, cx: &App) -> Vec<Item> {
    let w = Workspace::get(cx);
    let owner = session_name(id, w);
    crate::chat::chats_of(w.scope().id(), id, cx)
        .into_iter()
        .map(|c| {
            let role = chat_role(&c);
            let title = c.topic(cx);
            let title = if title == "New chat" {
                c.tab.place.clone()
            } else {
                title.into()
            };
            Item::Chat(title, format!("{owner} · {role}"), std::rc::Rc::new(c))
        })
        .collect()
}

pub(super) fn chat_role(c: &crate::chat::SessionChat) -> &'static str {
    if c.worker.is_some() {
        "Worker"
    } else if c.conductor {
        "Conductor"
    } else if c.past_only {
        "Earlier chat"
    } else {
        "Chat"
    }
}

pub(super) fn mr_number(query: &str) -> Option<u64> {
    let digits = query.trim().strip_prefix(['!', '#'])?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok().filter(|n| *n > 0)
}

fn new_session(name: &str, cx: &App) -> Vec<Row> {
    if name.is_empty() || Workspace::get(cx).id().is_none() {
        return vec![];
    }
    vec![Row {
        item: Item::NewSession {
            title: format!("New Session “{name}”"),
            name: name.to_owned(),
        },
        indices: vec![],
    }]
}

fn session_item(set: &detached_core::sessions::Workset) -> Item {
    if set.archived.is_some() {
        Item::Archived(set.id.clone(), set.name.clone())
    } else {
        Item::Session(set.id.clone(), set.name.clone())
    }
}
