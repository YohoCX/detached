//! What each mode of the palette lists, the way through it, and what a picked row does.

use std::collections::{HashMap, HashSet};

use detached_core::sessions::{MAIN, MAIN_NAME};
use detached_core::types::RepoInfo;
use gpui_kit::{App, Context, Entity, Focusable, ScrollStrategy, Window};
use kernel::calls::ScopeId;
use kernel::chat::Chat;
use kernel::doc::{Doc, Location};
use kernel::own::own;
use kernel::waiting::{Entry, Waiting};
use kernel::workspace::{View, Workspace};
use kit::basis::{Icon, give_back};
use kit::fuzzy;
use kit::patterns::walk;

use super::{Item, Mode, Palette, Row, Search, Seen, close, hits};
use crate::actions::{self, Action};
use crate::dock::RecentTab;
use crate::util::Chosen;
use crate::{dock, files, repos, settings, waiting};

/// The actions about git that keep the repositories up to date.
const SYNC: [&str; 6] = [
    "vcs.update",
    "vcs.fetch",
    "vcs.fetchAll",
    "vcs.pullAll",
    "vcs.prune",
    "vcs.pruneAll",
];
const BRANCHES: [&str; 3] = ["vcs.checkout", "vcs.newBranch", "vcs.deleteBranch"];
/// The most of one group while everything is searched.
pub(super) const FEW: usize = 5;

type Group = (&'static str, Vec<Row>);

/// The names of `action_group`, with the pages and tools that have no action.
pub(in crate::search) const GROUPS: [&str; 5] = ["Go to", "Tools", "Git", "Window", "Plugins"];

pub(in crate::search) fn action_group(a: &Action) -> &'static str {
    match a.group {
        actions::Group::Navigate | actions::Group::Search => "Go to",
        actions::Group::View => "Window",
        actions::Group::Vcs | actions::Group::Diff => "Git",
        actions::Group::Plugins => "Plugins",
    }
}

pub(in crate::search) fn action_icon(a: &Action) -> Icon {
    match a.id.split('.').next().unwrap_or_default() {
        "file" | "editor" => return Icon::File,
        "nav" if a.id == "nav.forward" => return Icon::Next,
        "nav" => return Icon::Back,
        "jira" => return Icon::Issue,
        "chat" | "agent" => return Icon::Chat,
        "terminal" => return Icon::Terminal,
        "app" | "keymap" => return Icon::Gear,
        _ => {}
    }
    match a.group {
        actions::Group::Navigate | actions::Group::Search => Icon::Search,
        actions::Group::View => Icon::Overview,
        actions::Group::Vcs | actions::Group::Diff => Icon::Branch,
        actions::Group::Plugins => Icon::Plugin,
    }
}

fn git_group(a: &Action) -> &'static str {
    match a.id {
        id if SYNC.contains(&id) => "Sync",
        id if BRANCHES.contains(&id) => "Branches",
        _ => "History and merge requests",
    }
}

fn can_run(item: &Item) -> bool {
    !matches!(item, Item::Action(_, Some(_)))
}

/// `items` under their names, in the order of `names`.
fn grouped(items: Vec<Item>, names: &[&'static str], of: fn(&Item) -> &'static str) -> Vec<Group> {
    let of_name = |name: &'static str| {
        let own: Vec<_> = items.iter().filter(|i| of(i) == name).cloned().collect();
        (name, hits(&own, ""))
    };
    names.iter().copied().map(of_name).collect()
}

/// One list, each group under its name.
fn listed(groups: Vec<Group>) -> Vec<Row> {
    let mut rows = Vec::new();
    for (name, found) in groups {
        if !found.is_empty() {
            rows.push(Row::group(name));
            rows.extend(found);
        }
    }
    rows
}

impl Palette {
    pub(super) fn rows(&self, window: &Window, cx: &App) -> Vec<Row> {
        let query = self.input.read(cx).value();
        match self.mode {
            Some(Mode::File) if !query.is_empty() => self.files.clone(),
            Some(Mode::File | Mode::Recent) => hits(&self.recent, &query),
            Some(Mode::Action) => self.action_rows(&query, window, cx),
            Some(Mode::Vcs) => {
                let mut git: Vec<_> = all_actions(window, cx)
                    .filter(|a| a.0.group == actions::Group::Vcs && a.0.id != "vcs.popup")
                    .map(|(a, off)| Item::Action(a, off))
                    .collect();
                if !query.trim().is_empty() {
                    return hits(&git, &query);
                }
                git.retain(can_run);
                let names = ["Sync", "Branches", "History and merge requests"];
                listed(grouped(git, &names, |i| match i {
                    Item::Action(a, _) => git_group(a),
                    _ => "",
                }))
            }
            Some(Mode::Everywhere) => self.everywhere(query.trim(), window, cx),
            Some(Mode::Tabs) => hits(&self.tabs, &query),
            Some(Mode::Checkout(_, writes)) => {
                checkouts(crate::search::api::checkouts(writes, cx), &query)
            }
            Some(Mode::Session) => self.session_rows(query.trim(), cx),
            None => vec![],
        }
    }

    /// Those that can be done here, grouped, until something is typed; then the best first.
    fn action_rows(&self, query: &str, window: &Window, cx: &App) -> Vec<Row> {
        let mut items: Vec<_> = crate::panel::tools(cx)
            .into_iter()
            .map(|tool| Item::DockApp {
                title: tool.title,
                name: tool.name,
                icon: tool.icon,
                action: tool.action,
            })
            .collect();
        let tools: Vec<_> = (items.iter())
            .filter_map(|i| match i {
                Item::DockApp { action, .. } => *action,
                _ => None,
            })
            .collect();
        items.extend(
            all_actions(window, cx)
                .filter(|(a, _)| !tools.contains(&a.id))
                .map(|(a, off)| Item::Action(a, off)),
        );
        if !query.trim().is_empty() {
            let mut rows = hits(&items, query);
            self.append_ext_docs(&mut rows);
            return rows;
        }
        items.retain(can_run);
        listed(grouped(items, &GROUPS, |i| match i {
            Item::Action(a, _) => action_group(a),
            _ => "Tools",
        }))
    }

    fn everywhere(&self, query: &str, window: &Window, cx: &App) -> Vec<Row> {
        let few = |rows: Vec<Row>| rows.into_iter().take(FEW).collect::<Vec<_>>();
        let sessions = Workspace::get(cx).sessions().iter();
        let missions: Vec<_> = sessions.filter(|s| s.visible()).map(session_item).collect();
        let missions = few(hits(&missions, query));
        let pages = crate::pages::listed(cx).into_iter().map(|page| Item::Page {
            id: page.id,
            title: page.title,
            icon: page.icon,
        });
        let mut pages: Vec<_> = pages.collect();
        if query.is_empty() {
            return listed(vec![
                ("Missions", missions),
                ("Recent files", few(hits(&self.recent, ""))),
                ("Go to", hits(&pages, "")),
            ]);
        }
        let w = Workspace::get(cx);
        let mains = w.repos().iter().filter(|r| r.worktree_of.is_none());
        let repositories = few(checkouts(mains.cloned().collect(), query));
        let titles: Vec<_> = pages.iter().map(|p| p.text().to_owned()).collect();
        let settings = settings::pages(cx).into_iter();
        pages.extend(settings.map(|(id, title, group)| Item::Settings { id, title, group }));
        let mut there = hits(&pages, query);
        let id = |item: &Item| match item {
            Item::Settings { id, .. } => Some(*id),
            _ => None,
        };
        let named: Vec<_> = there.iter().filter_map(|r| id(&r.item)).collect();
        let has = |id| !named.contains(&id) && settings::holds(id, query);
        pages.retain(|page| id(page).is_some_and(has));
        let (plugins, actions): (Vec<_>, Vec<_>) = all_actions(window, cx)
            .filter(|(a, _)| !titles.iter().any(|title| title == a.title))
            .map(|(a, off)| Item::Action(a, off))
            .partition(|i| matches!(i, Item::Action(a, _) if a.group == actions::Group::Plugins));
        let mut about = hits(&pages, "");
        let typed = query.to_lowercase();
        if there.is_empty()
            && !(actions.iter()).any(|a| a.text().to_lowercase().starts_with(&typed))
        {
            there.append(&mut about);
        }
        let mut rows = listed(vec![
            ("Missions", missions),
            ("Repositories", repositories),
            ("Go to", few(there)),
            ("Actions", few(hits(&actions, query))),
            ("Settings", few(about)),
            ("Files", self.files.clone()),
            ("Branches", few(hits(&self.branches, query))),
            ("Merge requests", self.merge_requests(query, cx)),
            ("Plugins", few(hits(&plugins, query))),
        ]);
        self.append_ext_docs(&mut rows);
        rows
    }

    fn session_rows(&self, query: &str, cx: &App) -> Vec<Row> {
        let w = Workspace::get(cx);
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
            return match items.is_empty() {
                true => new_session(query, cx),
                false => hits(&items, ""),
            };
        }
        let recent: Vec<_> = dock::recent_tabs(cx)
            .into_iter()
            .filter(|tab| query.is_empty() || !matches!(tab.doc, Doc::Chat { .. }))
            .collect();
        let mut missions = vec![Item::Session(MAIN.into(), MAIN_NAME.into())];
        missions.extend(
            (w.sessions().iter())
                .filter(|s| s.visible())
                .map(session_item),
        );
        let tabs: Vec<_> = dock::switchable_tabs(cx)
            .into_iter()
            .map(|(id, title)| Item::Tab(title, id))
            .collect();
        let archived: Vec<_> = (w.sessions().iter())
            .filter(|s| s.archived.is_some())
            .map(session_item)
            .collect();
        let mut groups = vec![
            ("Needs you", hits(&waiting_items(cx), query)),
            ("Recent", hits(&recent_items(&recent, cx), query)),
            ("Missions", hits(&missions, query)),
            ("Tabs", hits(&tabs, query)),
            (
                "Chats",
                self.session_hits(&other_chats(query, &recent, cx), query, cx),
            ),
            ("Archived", hits(&archived, query)),
        ];
        let acts: Vec<_> = ["mission.new", "session.addRepo", "session.archive"]
            .into_iter()
            .filter(|id| *id != "session.addRepo" || w.session_id() != MAIN)
            .filter_map(|id| actions::find(id).map(|a| Item::Action(*a, None)))
            // An untitled mission's chat already reads "New mission"; one row is enough.
            .filter(|a| {
                let mut shown = groups.iter().flat_map(|(_, rows)| rows);
                !shown.any(|r| r.item.text() == a.text())
            })
            .collect();
        groups.push(("Actions", hits(&acts, query)));
        let rows = listed(groups);
        match rows.is_empty() {
            true => new_session(query, cx),
            false => rows,
        }
    }

    /// The place of the row that is lit in `rows`.
    pub(super) fn lit(&self, rows: &[Row], cx: &App) -> usize {
        let picked = self.picked.as_ref();
        picked
            .and_then(|picked| picked.find(rows.iter().map(|row| row.item.key(cx))))
            .or_else(|| rows.iter().position(|row| row.item.selectable()))
            .unwrap_or(0)
    }

    pub(super) fn pick(&mut self, at: usize, rows: &[Row], cx: &App) {
        self.picked = rows.get(at).map(|row| Chosen {
            id: row.item.key(cx),
            at,
        });
    }

    pub(super) fn step(&mut self, by: isize, window: &Window, cx: &mut Context<Self>) {
        let rows = self.rows(window, cx);
        let mut sel = self.lit(&rows, cx);
        for _ in 0..by.unsigned_abs() {
            sel = walk(rows.len(), sel, by < 0, |n| rows[n].item.selectable());
        }
        self.light(sel, &rows, cx);
    }

    /// To the first row under the next name, or under the one before.
    pub(super) fn step_group(&mut self, back: bool, window: &Window, cx: &mut Context<Self>) {
        let rows = self.rows(window, cx);
        let sel = self.lit(&rows, cx);
        let starts =
            |n: usize| rows[n].item.selectable() && (n == 0 || !rows[n - 1].item.selectable());
        self.light(walk(rows.len(), sel, back, starts), &rows, cx);
    }

    fn light(&mut self, sel: usize, rows: &[Row], cx: &mut Context<Self>) {
        self.pick(sel, rows, cx);
        self.scroll.scroll_to_item(sel, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// The `n`th row that can be picked.
    pub(super) fn jump(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows(window, cx).into_iter();
        if let Some(row) = rows.filter(|r| r.item.selectable()).nth(n) {
            self.choose_item(row.item, window, cx);
        }
    }

    pub(super) fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows(window, cx);
        let lit = self.lit(&rows, cx);
        let Some(row) = rows.into_iter().nth(lit).filter(|r| r.item.selectable()) else {
            return;
        };
        self.choose_item(row.item, window, cx);
    }

    pub(super) fn restore_focus(&self, window: &mut Window, cx: &mut App) {
        if self.input.focus_handle(cx).is_focused(window)
            && let Some(before) = self.return_focus.clone()
        {
            // What it does may be for what had the keyboard.
            give_back(before, window, cx);
        }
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
        let checkout = own::<Search>(cx).checkout.take();
        self.restore_focus(window, cx);
        close(cx);
        match item {
            Item::Checkout { path, .. } => match checkout {
                Some(run) => run(path, window, cx),
                None => repos::open(&path, window, cx),
            },
            Item::File(loc)
                if matches!(self.mode, Some(Mode::File | Mode::Recent))
                    && (self.mode == Some(Mode::Recent)
                        || self.input.read(cx).value().is_empty()) =>
            {
                open_recent(loc, self.scope.clone(), cx);
            }
            Item::File(loc) => files::open(cx, loc),
            Item::Action(a, _) if a.id == "hints.open" => {
                crate::shell::show_labels_after_palette(window, cx);
            }
            Item::Action(a, _) => {
                actions::dispatch(window, cx, a.id);
            }
            Item::DockApp {
                action: Some(id), ..
            } => actions::dispatch(window, cx, id),
            Item::DockApp { name, .. } => dock::open(name, window, cx),
            Item::Page { id, .. } => crate::pages::open(&id, window, cx),
            Item::Settings { id, .. } => settings::open(cx, id),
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
                let work = crate::pages::Work {
                    text: name,
                    ..Default::default()
                };
                crate::pages::new_work(work, window, cx)
            }
            Item::Chat(_, _, chat) => {
                crate::shell::enter_session(window, cx);
                chat.open(cx);
            }
            Item::Waiting(_, entry) => waiting::open(&entry, cx),
            Item::Mr { repo, number, .. } => dock::show_mr(repo, number, window, cx),
            Item::Branch { repo, target, .. } => {
                repos::checkout(cx, &repo, target).detach();
            }
            Item::ExternalDoc(hit) => {
                crate::plugins::open_ext_doc(hit, window, cx);
            }
            Item::Group(_) | Item::Notice { .. } => {}
        }
    }
}

/// Opens a file of the list of recent ones, unless its session has left the screen by then.
fn open_recent(loc: Location, scope: ScopeId, cx: &mut App) {
    let w = Workspace::get(cx);
    let session = w.session_id().to_owned();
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
                Ok(_) => "The file is not in this mission.".into(),
                Err(error) => error.to_string(),
            };
            kernel::activity::say(error, true, cx);
        });
    })
    .detach();
}

fn all_actions(
    window: &Window,
    cx: &App,
) -> impl Iterator<Item = (Action, Option<&'static str>)> + use<> {
    actions::all_in(Some(window), cx).into_iter()
}

/// The `repos` whose name, or folder and name, the query matches.
fn checkouts(repos: Vec<RepoInfo>, query: &str) -> Vec<Row> {
    let folders = crate::util::repo_folders(&repos);
    let items: Vec<_> = repos
        .into_iter()
        .map(|repo| {
            let logical = repo.worktree_of.as_deref().unwrap_or(&repo.path);
            Item::Checkout {
                name: crate::util::folder_name(logical).to_owned(),
                folder: folders.get(&repo.path).cloned().unwrap_or_default(),
                path: repo.path,
            }
        })
        .collect();
    let mut rows = hits(&items, query);
    if query.trim().is_empty() {
        return rows;
    }
    let path_of = |item: &Item| match item {
        Item::Checkout { path, .. } => path.clone(),
        _ => String::new(),
    };
    let seen: HashSet<_> = rows.iter().map(|r| path_of(&r.item)).collect();
    let extra = items.into_iter().filter(|item| {
        matches!(item, Item::Checkout { name, folder, path }
            if !seen.contains(path) && !folder.is_empty()
                && fuzzy::among(query, &[&format!("{folder}/{name}")]))
    });
    rows.extend(extra.map(|item| Row {
        item,
        indices: vec![],
    }));
    rows
}

fn waiting_items(cx: &App) -> Vec<Item> {
    let scope = Workspace::get(cx).scope().id();
    let here = |entry: &&Entry| match &entry.scope {
        Some(s) => s == scope,
        None => {
            scope.is_local()
                && waiting::owner(entry, cx).is_some_and(|(ws, _)| ws == scope.workspace)
        }
    };
    (Waiting::get(cx).entries().filter(here))
        .map(|entry| {
            let (label, detail, _) = waiting::label(entry, cx);
            Item::Waiting(format!("{label} · {detail}"), entry.clone())
        })
        .collect()
}

/// Whether the chat asks something: its row stands under "Needs you".
fn has_ask(session: &str, repo: &str, n: u32, cx: &App) -> bool {
    let scope = Workspace::get(cx).scope().id();
    kernel::chat::find(scope, session, repo, n, cx).is_some_and(|chat| {
        let mut sessions = chat.read(cx).sessions.iter();
        sessions.any(|s| Waiting::get(cx).has_ask(s.entity_id()))
    })
}

fn recent_items(recent: &[RecentTab], cx: &App) -> Vec<Item> {
    let scope = Workspace::get(cx).scope().id();
    let mut items = Vec::new();
    for tab in recent {
        let mut tab = tab.clone();
        if let Doc::Chat { repo, n } = &tab.doc {
            if has_ask(&tab.session, repo, *n, cx) {
                continue;
            }
            if let Some(chat) = kernel::chat::find(scope, &tab.session, repo, *n, cx)
                && let Some(title) = chat.read(cx).topic(cx).and_then(|t| t.lines().next())
            {
                tab.title = title.to_owned();
            }
        }
        items.push(Item::Recent(tab));
    }
    items
}

/// The chats of every session; with nothing typed, those that no group above shows.
fn other_chats(query: &str, recent: &[RecentTab], cx: &App) -> Vec<Item> {
    let shown = |id: &str, c: &crate::chat::SessionChat| {
        let (repo, n) = (&c.tab.repo, c.tab.n);
        has_ask(id, repo, n, cx)
            || recent.iter().any(|tab| {
                tab.session == id
                    && matches!(&tab.doc, Doc::Chat { repo: r, n: m } if r == repo && *m == n)
            })
    };
    let sessions = Workspace::get(cx).sessions().iter();
    let ids = sessions.filter(|s| s.visible()).map(|s| s.id.as_str());
    std::iter::once(MAIN)
        .chain(ids)
        .flat_map(|id| {
            chat_items(id, cx).into_iter().filter(move |item| {
                let Item::Chat(_, _, c) = item else {
                    return false;
                };
                !query.is_empty()
                    || c.past_only
                    || (c.worker.is_some() && c.tab.chat.is_none())
                    || !shown(id, c)
            })
        })
        .collect()
}

fn seen(chat: &Chat, cx: &App) -> Vec<Seen> {
    let sessions = chat.sessions.iter();
    let seen = sessions.map(|s| (s.entity_id(), s.read(cx).items.writes()));
    seen.collect()
}

impl Palette {
    fn session_hits(&self, items: &[Item], query: &str, cx: &App) -> Vec<Row> {
        let mut rows = hits(items, query);
        if query.is_empty() {
            return rows;
        }
        let found: HashSet<_> = rows
            .iter()
            .filter_map(|r| match &r.item {
                Item::Chat(_, _, c) => Some(std::rc::Rc::as_ptr(c)),
                _ => None,
            })
            .collect();
        let saved = self
            .chats
            .as_ref()
            .filter(|s| s.query == query)
            .and_then(|s| s.matches.as_ref());
        for item in items {
            let Item::Chat(_, owner, chat) = item else {
                continue;
            };
            if found.contains(&std::rc::Rc::as_ptr(chat)) {
                continue;
            }
            let in_saved = saved.is_some_and(|ids| {
                ids.contains(&chat.key(cx))
                    || chat.tab.chat.as_ref().is_some_and(|c| {
                        c.read(cx)
                            .sessions
                            .iter()
                            .any(|s| s.read(cx).id.as_deref().is_some_and(|id| ids.contains(id)))
                    })
            });
            let matches = fuzzy::among(query, &[owner, &chat.tab.place])
                || in_saved
                || (chat.tab.chat.as_ref()).is_some_and(|chat| self.said(chat, query, cx));
            if matches {
                rows.push(Row {
                    item: item.clone(),
                    indices: vec![],
                });
            }
        }
        rows
    }

    /// Whether the words as they are typed stand in the chat. What was said is long: it is read
    /// again only for other words, or once more was said.
    fn said(&self, chat: &Entity<Chat>, query: &str, cx: &App) -> bool {
        let lower = query.to_lowercase();
        let contains = |s: &str| s.to_lowercase().contains(&lower);
        let c = chat.read(cx);
        if c.queued(cx).iter().any(|text| contains(text)) {
            return true;
        }
        let mut said = self.said.borrow_mut();
        if said.0 != lower {
            *said = (lower.clone(), HashMap::new());
        }
        let now = seen(c, cx);
        if let Some((_, has)) = said.1.get(&chat.entity_id()).filter(|(at, _)| *at == now) {
            return *has;
        }
        let has = c.feed(cx).any(|(_, item)| match item {
            kernel::session::Item::Text(text) => contains(text),
            _ => item.asked().is_some_and(contains),
        });
        said.1.insert(chat.entity_id(), (now, has));
        has
    }
}

pub(super) fn session_name<'a>(id: &str, w: View<'a>) -> &'a str {
    w.sessions()
        .iter()
        .find(|s| s.id == id)
        .map_or(MAIN_NAME, |s| &s.name)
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

fn chat_role(c: &crate::chat::SessionChat) -> &'static str {
    if c.worker.is_some() {
        "Worker"
    } else if c.conductor {
        "Lead"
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
            title: format!("New mission “{name}”"),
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

/// Normalizes a pasted file query: strips a trailing line place, turns `\` into `/`, and trims a
/// matching repository folder (narrowing `repos` to it).
pub(super) fn file_query(
    raw: &str,
    repos: Vec<String>,
) -> Option<(String, Option<u32>, Vec<String>)> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let (path, line) = detached_core::links::split_place(raw);
    let inside = repos
        .iter()
        .filter_map(|repo| {
            let rel = detached_core::any_path::inside_slashed(path, repo)?;
            (!rel.is_empty()).then(|| (repo.len(), repo.clone(), rel))
        })
        .max_by_key(|(len, _, _)| *len);
    let (query, repos) = match inside {
        Some((_, repo, rel)) => (rel, vec![repo]),
        None => {
            let slashed = path.replace('\\', "/");
            let mut clean = slashed.as_str();
            while let Some(rest) = clean.strip_prefix("./") {
                clean = rest;
            }
            (clean.to_owned(), repos)
        }
    };
    (!query.is_empty()).then_some((query, line, repos))
}

#[cfg(test)]
mod tests {
    use super::file_query;

    #[test]
    fn file_query_splits_place_normalizes_slashes_and_strips_repo_root() {
        let unix = vec!["/work/api".into(), "/work/web".into()];
        assert_eq!(
            file_query("src/main.rs:42:7", unix.clone()),
            Some(("src/main.rs".into(), Some(42), unix.clone()))
        );
        assert_eq!(
            file_query(r".\sub\leaf.txt#L12-L20", unix.clone()),
            Some(("sub/leaf.txt".into(), Some(12), unix.clone()))
        );
        assert_eq!(
            file_query("/work/web/notes.txt:2", unix),
            Some(("notes.txt".into(), Some(2), vec!["/work/web".into()]))
        );
        let win = vec![r"C:\work\api".into(), r"C:\work\web".into()];
        assert_eq!(
            file_query(r"C:\work\web\src\main.rs:10", win),
            Some(("src/main.rs".into(), Some(10), vec![r"C:\work\web".into()]))
        );
        assert_eq!(file_query("  #L42 ", vec!["/work/api".into()]), None);
    }
}
