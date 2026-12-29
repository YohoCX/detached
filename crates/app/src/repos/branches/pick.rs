//! One way to choose a branch: a list with a search, over whatever asks for it.

use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use detached_core::git::error_summary;
use detached_core::types::Branches;
use gpui_kit::{App, AppContext, Context, ElementId, Entity, SharedString, Task, Window};
use kernel::calls::Scope;
use kernel::repo;
use kernel::resource::{Interest, Resource};
use kit::Tone;
use kit::basis::Icon;
use kit::controls::{Button, button};
use kit::fuzzy;
use kit::patterns::{Chooser, Level, Line, group, level, line};
use kit::tokens::width;

use crate::window;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Chosen {
    /// One of the lines before the branches, by its place.
    Own(usize),
    Branch(String),
    /// What was typed and is no branch of the list.
    Other(String),
}

impl Chosen {
    /// What to give Git; nothing for a line of its own.
    pub fn name(self) -> String {
        match self {
            Chosen::Own(_) => String::new(),
            Chosen::Branch(name) | Chosen::Other(name) => name,
        }
    }
}

const DEBOUNCE: Duration = Duration::from_millis(200);

/// Whether what is typed is a commit that can be taken, or why not.
type Check = Rc<dyn Fn(String, &mut App) -> Task<Result<(), String>>>;

/// What is typed for a list that takes any commit, and what Git says of it.
struct Revision {
    act: &'static str,
    check: Check,
    typed: String,
    found: Option<Result<(), String>>,
    _look: Option<Task<()>>,
}

impl Revision {
    fn look(&mut self, typed: &str, cx: &mut Context<Self>) {
        (self.typed, self.found) = (typed.to_owned(), None);
        let rest = cx.background_executor().timer(DEBOUNCE);
        self._look = (!typed.is_empty()).then(|| {
            kernel::spawn_entity(cx, async move |this, cx| {
                rest.await;
                let check =
                    this.update(cx, |this, cx| (this.check.clone())(this.typed.clone(), cx));
                let Ok(check) = check else { return };
                let found = check.await;
                _ = this.update(cx, |this, cx| {
                    this.found = Some(found);
                    cx.notify();
                });
            })
        });
        cx.notify();
    }

    fn off(&self) -> Option<String> {
        match &self.found {
            None => Some("Checking…".into()),
            Some(found) => found.clone().err(),
        }
    }
}

type Groups = Box<dyn Fn(&Branches, &App) -> Vec<(&'static str, Vec<(String, String)>)>>;
type OnPick = Rc<dyn Fn(Chosen, &mut Window, &mut App)>;

pub(crate) struct BranchPick {
    title: SharedString,
    find: SharedString,
    scope: Scope,
    repo: Option<String>,
    groups: Groups,
    own: Vec<&'static str>,
    here: Option<Chosen>,
    other: bool,
    revision: Option<Entity<Revision>>,
    stays: bool,
}

/// Asks for a branch of `repo`: one of `names`. Without a repository only lines of its own are
/// there to choose from.
pub(crate) fn branch_pick(
    title: impl Into<SharedString>,
    scope: &Scope,
    repo: Option<&str>,
    names: impl Fn(&Branches, &App) -> Vec<String> + 'static,
) -> BranchPick {
    BranchPick {
        title: title.into(),
        find: "Find a branch".into(),
        scope: scope.clone(),
        repo: repo.map(String::from),
        groups: Box::new(move |b, cx| {
            let items = names(b, cx).into_iter().map(|n| (n.clone(), n)).collect();
            vec![("Branches", items)]
        }),
        own: Vec::new(),
        here: None,
        other: false,
        revision: None,
        stays: false,
    }
}

impl BranchPick {
    /// Lists branches under named heads, each entry as `(label, value)`.
    pub fn grouped(
        mut self,
        groups: impl Fn(&Branches, &App) -> Vec<(&'static str, Vec<(String, String)>)> + 'static,
    ) -> Self {
        self.groups = Box::new(groups);
        self
    }

    /// Lines before the branches.
    pub fn own<const N: usize>(mut self, lines: [&'static str; N]) -> Self {
        self.own = lines.to_vec();
        self
    }

    /// The one that is chosen now.
    pub fn here(mut self, chosen: impl Into<Option<Chosen>>) -> Self {
        self.here = chosen.into();
        self
    }

    /// What is typed can be taken as it is; `find` says what else than a branch it may be.
    pub fn other(mut self, find: &'static str) -> Self {
        (self.other, self.find) = (true, find.into());
        self
    }

    /// What is typed and is no branch is one line more, `act` before it, once `check` lets it.
    pub fn revision(
        mut self,
        act: &'static str,
        check: impl Fn(String, &mut App) -> Task<Result<(), String>> + 'static,
        cx: &mut App,
    ) -> Self {
        self.find = "Find a branch, or write a tag or a commit".into();
        self.revision = Some(cx.new(|_| Revision {
            act,
            check: Rc::new(check),
            typed: String::new(),
            found: None,
            _look: None,
        }));
        self
    }

    /// Its list stays open after a choice.
    pub(super) fn stays(mut self, stays: bool) -> Self {
        self.stays = stays;
        self
    }

    fn source(&self, cx: &mut App) -> Option<Entity<Resource<Branches>>> {
        let repo = self.repo.as_ref()?;
        Some(repo::branches(cx, &self.scope, repo))
    }

    pub fn open(
        self,
        on_pick: impl Fn(Chosen, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (source, revision) = (self.source(cx), self.revision.clone());
        let first = self.level(on_pick, cx);
        let chooser = cx.new(|cx| {
            if let Some(source) = source {
                cx.observe(&source, |_, _, cx| cx.notify()).detach();
            }
            let chooser = Chooser::new("branch.pick", first, "", window::sink_over, window, cx);
            let Some(revision) = revision else {
                return chooser;
            };
            cx.observe(&revision, |_, _, cx| cx.notify()).detach();
            chooser.on_typed(move |typed, cx| {
                revision.update(cx, |revision, cx| revision.look(typed.trim(), cx));
            })
        });
        window::float_over(chooser, window, cx);
    }

    pub(super) fn level(
        self,
        on_pick: impl Fn(Chosen, &mut Window, &mut App) + 'static,
        cx: &mut App,
    ) -> Level {
        let source = self.source(cx).map(|source| Interest::new(source, cx));
        let on_pick: OnPick = Rc::new(on_pick);
        let (title, find) = (self.title.clone(), self.find.clone());
        level(title, find, move |typed, cx| {
            let source = source.as_ref().map(|source| source.read(cx));
            self.lines(typed.trim(), source, &on_pick, cx)
        })
        .none("No branches")
    }

    /// The exact one first, then what is like it.
    fn lines(
        &self,
        typed: &str,
        source: Option<&Resource<Branches>>,
        on_pick: &OnPick,
        cx: &App,
    ) -> Vec<Line> {
        let one = |label: String, to: Chosen, hits: Vec<usize>| {
            let (here, on_pick) = (self.here.as_ref() == Some(&to), on_pick.clone());
            let line = line(label).typed(hits).here(here);
            let line = match here {
                true => line.dot(Tone::Good, "Chosen now"),
                false => line.icon(Icon::Branch),
            };
            let line = if self.stays { line.stays() } else { line };
            line.on_pick(move |window, cx| on_pick(to.clone(), window, cx))
        };
        let own: Vec<_> = self
            .own
            .iter()
            .enumerate()
            .map(|(n, line)| (line.to_string(), Chosen::Own(n)))
            .collect();
        let read = source.and_then(|source| source.value.as_ref());
        let mut sections = read.map(|b| (self.groups)(b, cx)).unwrap_or_default();
        let missing_here = match &self.here {
            Some(Chosen::Branch(here))
                if !here.is_empty()
                    && !sections
                        .iter()
                        .any(|(_, items)| items.iter().any(|(_, v)| v == here)) =>
            {
                let label = here.trim_start_matches("refs/remotes/").to_owned();
                Some((label, Chosen::Branch(here.clone())))
            }
            _ => None,
        };
        let error = source.and_then(|source| source.error.as_deref());
        let status = match (error, read) {
            (Some(e), _) => Some(error_summary(e)),
            (None, None) => source.map(|_| "Reading the branches…".into()),
            _ => None,
        };
        if typed.is_empty() {
            let line = |(label, to)| one(label, to, vec![]);
            let mut out: Vec<_> = own.into_iter().map(&line).collect();
            if let Some(status) = status {
                out.push(group(status));
                if let Some(here) = missing_here {
                    out.push(line(here));
                }
                return out;
            }
            if let Some(here) = missing_here {
                let entry = (here.0, here.1.name());
                match sections.first_mut() {
                    Some((_, items)) => items.insert(0, entry),
                    None => sections.push(("Branches", vec![entry])),
                }
            }
            let heads = sections.len() > 1 || !self.own.is_empty();
            for (head, items) in sections {
                if items.is_empty() {
                    continue;
                }
                if heads {
                    out.push(group(head));
                }
                out.extend(
                    items
                        .into_iter()
                        .map(|(label, value)| line((label, Chosen::Branch(value)))),
                );
            }
            return out;
        }
        let entries = sections
            .into_iter()
            .flat_map(|(_, items)| items)
            .map(|(label, value)| (label, Chosen::Branch(value)));
        let all: Vec<_> = own.into_iter().chain(missing_here).chain(entries).collect();
        let mut found = fuzzy::filter(&all, typed, |(label, _)| label);
        found.sort_by_key(|hit| hit.item.0 != typed);
        let found = found.into_iter().map(|hit| {
            let (label, to) = hit.item.clone();
            one(label, to, hit.indices)
        });
        let new = self.other && all.iter().all(|(label, _)| label != typed);
        let new = new.then(|| {
            let to = Chosen::Other(typed.to_owned());
            one(format!("Use “{typed}”"), to, vec![])
        });
        let revision = self.revision.as_ref().map(|revision| revision.read(cx));
        let revision = revision.filter(|_| all.iter().all(|(label, _)| label != typed));
        let revision = revision.map(|revision| {
            let (label, off) = (format!("{} {typed}", revision.act), revision.off());
            let line = one(label, Chosen::Other(typed.to_owned()), vec![]);
            line.aside(off.clone()).off(off)
        });
        found
            .chain(new)
            .chain(revision)
            .chain(status.map(group))
            .collect()
    }
}

/// The button that shows the chosen branch and asks for another.
pub(crate) fn branch_button(id: impl Into<ElementId>, name: &str) -> Button {
    let name = if name.is_empty() {
        "Choose a branch"
    } else {
        name
    };
    button(id, name.to_owned())
        .icon(Icon::Branch)
        .shrinks(width::tag() * 2.)
        .opens()
}

/// A branch of a server under the server's name.
pub(crate) fn remote_names(b: &Branches) -> impl Iterator<Item = String> + '_ {
    b.remote.iter().map(|r| format!("{}/{}", r.remote, r.name))
}

/// Local ones, then those of servers.
pub(crate) fn all_names(b: &Branches, _: &App) -> Vec<String> {
    let local = b.local.iter().map(|b| b.name.clone());
    local.chain(remote_names(b)).collect()
}

/// Every name once, whether the branch is here or on a server.
pub(crate) fn short_names(b: &Branches) -> Vec<String> {
    let local = b.local.iter().map(|b| &b.name);
    let mut seen = HashSet::new();
    (local.chain(b.remote.iter().map(|b| &b.name)))
        .filter(|name| seen.insert(*name))
        .cloned()
        .collect()
}
