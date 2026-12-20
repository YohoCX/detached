use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use detached_core::backend::Past;
use gpui_kit::App;

use super::super::{State, Tab, label};
use super::{ChatList, Filter, Key, Line, folders};
use crate::util::{clip, in_folder};
use kernel::session::Item;
use kernel::ui_state;
use kernel::workspace::Workspace;

/// Past conversations shown per place before its Show more.
const PER_PLACE: usize = 5;
/// The groups with the newest past conversations, open until toggled.
const RECENT: usize = 3;

/// A place's open chats and its past conversations.
#[derive(Default)]
struct Group {
    open: Vec<Line>,
    past: Vec<Past>,
    newest: u64,
}

/// The ui_state prefixes of a group's open state: its own, then the old tree's.
pub(super) fn prefixes(archived: bool) -> (&'static str, &'static str) {
    match archived {
        true => ("chats.group.archived", "chats.archived"),
        false => ("chats.group", "chats.tree"),
    }
}

/// A group's open state as toggled, else as the old tree left it: a folder's own chats were its
/// `#here` node, and a folder's node that held repos says nothing of its own chats.
fn stored(path: &str, archived: bool, cx: &App) -> Option<bool> {
    let (new, old) = prefixes(archived);
    let scope = Workspace::get(cx).scope().id();
    if !scope.is_local() {
        return ui_state::get(&scope.ui_key(new, &[path]), cx);
    }
    let dir = path.trim_end_matches(['/', '\\']);
    let repos = Workspace::get(cx).repos();
    let held = folders(cx).iter().any(|f| f == path)
        && repos
            .iter()
            .any(|r| r.path != path && in_folder(&r.path, dir));
    let mut keys = vec![format!("{new}.{path}"), format!("{old}.{path}#here")];
    if !held {
        keys.push(format!("{old}.{path}"));
    }
    keys.iter().find_map(|k| ui_state::get(k, cx))
}

/// Each place's label, with its parent folder's name before one another place shares.
fn names(paths: &[(&str, String)]) -> Vec<String> {
    let parts = |p: &str| -> Vec<String> {
        let all = p.split(['/', '\\']).filter(|s| !s.is_empty());
        all.map(String::from).collect()
    };
    let named = paths.iter().map(|(p, b)| {
        let (p, k) = (parts(p), parts(b).len());
        let shared = paths.iter().filter(|(_, name)| name == b).count() > 1;
        match p.len().checked_sub(k + 1) {
            Some(i) if shared => format!("{}/{b}", p[i]),
            _ => b.clone(),
        }
    });
    named.collect()
}

fn tick(n: &mut usize) -> usize {
    *n += 1;
    *n - 1
}

fn has(q: &str, text: &str) -> bool {
    q.is_empty() || text.to_lowercase().contains(q)
}

impl ChatList {
    /// The conversations `archived` or not that the filter and the search keep, by place: its
    /// open chats, then the past ones no open chat goes on with, newest first. Places with an
    /// open chat lead, then the newest.
    fn groups(
        &self,
        archived: bool,
        open: &[Tab],
        filter: Filter,
        cx: &App,
    ) -> Vec<(String, Group)> {
        let q = self.query(cx);
        let ids = Self::open_ids(open, cx);
        let mut seen: HashMap<String, Past> = HashMap::new();
        let mut groups: BTreeMap<String, Group> = BTreeMap::new();
        for ((place, provider), past) in &self.past {
            for p in past.read(cx).value.iter().flatten().filter(|p| p.owned) {
                let place = p.cwd.as_ref().unwrap_or(place);
                let name = label(place, cx);
                if ids.iter().any(|(x, id)| x == provider && *id == p.id) {
                    seen.insert(p.id.clone(), p.clone());
                } else if p.archived() == archived
                    && filter != Filter::Active
                    && (has(&q, &p.title) || has(&q, &name))
                {
                    let g = groups.entry(place.clone()).or_default();
                    g.newest = g.newest.max(p.modified);
                    g.past.push(p.clone());
                }
            }
        }
        if !archived && filter != Filter::Inactive {
            for tab in open {
                let chat = tab.chat.as_ref().map(|s| s.read(cx));
                let past = chat.and_then(|s| seen.get(s.conversation(cx)?));
                let topic = chat
                    .and_then(|s| s.topic(cx))
                    .and_then(|t| t.lines().map(str::trim).find(|l| !l.is_empty()));
                let title = past
                    .map(|p| p.title.trim())
                    .filter(|t| !t.is_empty())
                    .or(topic)
                    .unwrap_or("New chat");
                let said = |i: &Item| matches!(i, Item::User(t) if has(&q, t));
                if has(&q, title)
                    || has(&q, &tab.place)
                    || chat.is_some_and(|s| {
                        s.queued(cx).iter().any(|t| has(&q, t)) || s.feed(cx).any(|(_, i)| said(i))
                    })
                {
                    let at = past.map(|p| p.modified);
                    let g = groups.entry(tab.repo.clone()).or_default();
                    g.newest = g.newest.max(at.unwrap_or(0));
                    g.open.push(Line::Open {
                        repo: tab.repo.clone(),
                        n: tab.n,
                        owner: tab.owner.clone(),
                        state: chat.map_or(State::Idle, |s| s.state(cx)),
                        place: tab.place.clone(),
                        title: clip(title, 256),
                        at,
                    });
                }
            }
        }
        let mut out: Vec<_> = groups.into_iter().collect();
        for (_, g) in &mut out {
            g.past.sort_by(|a, b| {
                let tie = || (&a.provider, &a.id).cmp(&(&b.provider, &b.id));
                b.modified.cmp(&a.modified).then_with(tie)
            });
        }
        out.sort_by_key(|(_, g)| (g.open.is_empty(), Reverse(g.newest)));
        out
    }

    /// `groups` as rows: each group, then while it is open its chats, up to `PER_PLACE` past
    /// ones unless `more` holds it. A group opens and closes at a click, and stays so; untouched,
    /// it is open when it has an open chat or one of the `RECENT` newest past ones. A search opens
    /// every group it matches in and shows all its rows.
    fn push(&self, out: &mut Vec<Line>, groups: Vec<(String, Group)>, archived: bool, cx: &App) {
        let searching = !self.query(cx).is_empty();
        let mut ranked: Vec<_> = groups.iter().filter(|(_, g)| !g.past.is_empty()).collect();
        ranked.sort_by_key(|(_, g)| Reverse(g.past[0].modified));
        let recent: HashSet<String> = ranked.iter().take(RECENT).map(|(p, _)| p.clone()).collect();
        let paths: Vec<_> = groups
            .iter()
            .map(|(path, group)| {
                let name = match group.open.first() {
                    Some(Line::Open { place, .. }) => place.clone(),
                    _ => label(path, cx),
                };
                (path.as_str(), name)
            })
            .collect();
        let names = names(&paths);
        for ((path, g), name) in groups.into_iter().zip(names) {
            let fresh = !g.open.is_empty() || recent.contains(&path);
            let open = searching || stored(&path, archived, cx).unwrap_or(fresh);
            let all = searching || self.more.contains(&Key::More(path.clone(), archived));
            let left = match all {
                true => 0,
                false => g.past.len().saturating_sub(PER_PLACE),
            };
            let count = g.open.len() + g.past.len();
            let shown = g.past.len() - left;
            out.push(Line::Group {
                path: path.clone(),
                name,
                archived,
                open,
                count,
            });
            if open {
                out.extend(g.open);
                let place = label(&path, cx);
                let past = g.past.into_iter().take(shown);
                out.extend(past.map(|p| Line::Past(p, place.clone())));
                if left > 0 {
                    out.push(Line::More {
                        path,
                        archived,
                        left,
                    });
                }
            }
        }
    }

    /// The rows in order: the groups, then behind Archived the archived ones.
    pub(super) fn lines(&self, cx: &App) -> Vec<Line> {
        let open = Self::open_tabs(cx);
        let filter = if self.has_both_buckets(&open, cx) {
            self.filter
        } else {
            Filter::All
        };
        self.lines_for(&open, filter, cx)
    }

    fn lines_for(&self, open: &[Tab], filter: Filter, cx: &App) -> Vec<Line> {
        let mut out = vec![];
        self.push(&mut out, self.groups(false, open, filter, cx), false, cx);
        let archived = self.groups(true, open, filter, cx);
        let n: usize = archived.iter().map(|(_, g)| g.past.len()).sum();
        if n > 0 {
            out.push(Line::Archived(n));
            if self.show_archived {
                self.push(&mut out, archived, true, cx);
            }
        }
        out
    }

    pub(super) fn sync_lines(&mut self, open: &[Tab], cx: &App) -> Rc<Vec<(usize, Line)>> {
        let lines = self.lines_for(open, self.filter, cx);
        let mut n = [0usize; 4];
        let indexed: Vec<(usize, Line)> = lines
            .into_iter()
            .map(|l| {
                let ix = match &l {
                    Line::Group { .. } => tick(&mut n[0]),
                    Line::Open { .. } => tick(&mut n[1]),
                    Line::Past(..) => tick(&mut n[2]),
                    Line::More { .. } => tick(&mut n[3]),
                    Line::Archived(_) => 0,
                };
                (ix, l)
            })
            .collect();
        let keys: Vec<(Key, bool, u8)> = indexed
            .iter()
            .map(|(kind_ix, l)| {
                let key = l.key();
                let deleting = self.deleting.as_ref() == Some(&key);
                let gap = match l {
                    Line::Group { .. } if *kind_ix > 0 => 1,
                    Line::Archived(_) => 2,
                    _ => 0,
                };
                (key, deleting, gap)
            })
            .collect();
        ui::util::sync_list(&self.list, &mut self.list_keys, keys);
        Rc::new(indexed)
    }
}
