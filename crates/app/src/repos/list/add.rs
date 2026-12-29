//! The window that adds repositories: those found in a folder, or one cloned from a link.

use std::collections::BTreeSet;

use detached_core::any_path;
use detached_core::error::Error;
use detached_core::types::RepoInfo;
use gpui_kit::{
    App, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, PathPromptOptions,
    Render, Styled, Subscription, Task, WeakEntity, Window, div, prelude::FluentBuilder,
};
use kernel::activity::Activity;
use kernel::calls::{CLONE, Scope, WorkspaceEdit, clone_path};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, row, small};
use kit::controls::{
    Button, FieldEvent, FieldState, button, checkbox, field, icon_button, search, segmented, toggle,
};
use kit::patterns::{list_row, setting, sheet};
use kit::tokens::space;

use super::Repositories;
use crate::pages;
use crate::repos::{ready_workspace, repository, select_workspace};
use crate::util::{MANY, folder_name, fuzzy};

pub(crate) fn open_add(window: &mut Window, cx: &mut App) {
    open_add_or(None, window, cx);
}

pub(crate) fn open_add_or(on_cancel: Option<fn(&mut App)>, window: &mut Window, cx: &mut App) {
    pages::open(pages::REPOSITORIES, window, cx);
    let view = pages::view(window, cx).and_then(|v| v.downcast::<Repositories>().ok());
    if let Some(view) = view {
        view.update(cx, |this, cx| {
            this.on_cancel = on_cancel;
            this.open_add(window, cx);
        });
    }
}

const FIND: &str = "Find a repository";
pub(super) const NOT_FOUND: &str = "No repository has this in its name.";

/// The folders inside the one that is written, to walk through a host's disk.
#[derive(Default)]
struct Walk {
    parent: Option<String>,
    children: Vec<String>,
}

pub(super) struct Add {
    page: WeakEntity<Repositories>,
    scope: Scope,
    by_link: bool,
    folder: Entity<FieldState>,
    link: Entity<FieldState>,
    parent: Entity<FieldState>,
    /// Narrows `found`.
    find: Entity<FieldState>,
    /// The folder `found` is about.
    looked: String,
    found: Vec<RepoInfo>,
    /// The paths not to add.
    left: BTreeSet<String>,
    walk: Walk,
    read_only: bool,
    fault: Option<String>,
    looking: Option<Task<()>>,
    walking: Option<Task<()>>,
    busy: bool,
    _subs: Vec<Subscription>,
}

impl Add {
    pub fn new(
        page: WeakEntity<Repositories>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input = |hint: &'static str, text: String, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut state = FieldState::new(window, cx).placeholder(hint);
                state.set_value(text, window, cx);
                state
            })
        };
        let scope = Workspace::get(cx).scope().clone();
        let folder = input("/path/to/folder", String::new(), cx);
        let link = input("https://… or git@…", String::new(), cx);
        let find = input(FIND, String::new(), cx);
        let parent = input("/path/to/folder", beside_the_others(&scope, cx), cx);
        let on_folder = |this: &mut Self, _, e: &FieldEvent, cx: &mut Context<Self>| match e {
            FieldEvent::PressEnter { .. } => this.look(cx),
            _ => cx.notify(),
        };
        let mut this = Self {
            page,
            by_link: false,
            looked: String::new(),
            found: vec![],
            left: BTreeSet::new(),
            walk: Walk::default(),
            read_only: false,
            fault: None,
            looking: None,
            walking: None,
            busy: false,
            _subs: vec![
                cx.subscribe(&folder, on_folder),
                cx.subscribe(&link, |_, _, _: &FieldEvent, cx| cx.notify()),
                cx.subscribe(&parent, |_, _, _: &FieldEvent, cx| cx.notify()),
                cx.subscribe(&find, |_, _, _: &FieldEvent, cx| cx.notify()),
                cx.observe(&Activity::global(cx), |_, _, cx| cx.notify()),
            ],
            scope,
            folder,
            link,
            parent,
            find,
        };
        if !this.scope.id().is_local() {
            this.walk_to(None, cx);
        }
        this
    }

    pub(super) fn is_of(&self, scope: &Scope) -> bool {
        self.scope.id() == scope.id()
    }

    fn written(state: &Entity<FieldState>, cx: &Context<Self>) -> String {
        state.read(cx).value().trim().to_owned()
    }

    /// Whether `found` is about the folder that is written.
    fn is_read(&self, cx: &Context<Self>) -> bool {
        let written = Self::written(&self.folder, cx);
        any_path::trimmed(&written) == self.looked
    }

    fn choose(&mut self, to: Entity<FieldState>, window: &mut Window, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        };
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let path = crate::util::ask_paths(options, cx)
                .await
                .and_then(|paths| paths.into_iter().next());
            let Some(path) = path else { return };
            _ = this.update_in(cx, |this, window, cx| {
                let path = path.to_string_lossy().into_owned();
                to.update(cx, |s, cx| s.set_value(path, window, cx));
                if to == this.folder {
                    this.look(cx);
                }
            });
        })
        .detach();
    }

    /// Finds the repositories in the written folder.
    fn look(&mut self, cx: &mut Context<Self>) {
        let folder = Self::written(&self.folder, cx);
        let folder = any_path::trimmed(&folder).to_owned();
        if folder.is_empty() {
            return;
        }
        self.fault = None;
        let done = self.scope.find_repos(cx, folder.clone());
        self.looking = Some(cx.spawn(async move |this, cx| {
            let found = done.await;
            _ = this.update(cx, |this, cx| {
                this.looking = None;
                this.left.clear();
                match found {
                    Ok(found) => (this.looked, this.found) = (folder, found),
                    Err(e) => {
                        (this.looked, this.found) = (String::new(), vec![]);
                        this.fault = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn walk_to(&mut self, folder: Option<String>, cx: &mut Context<Self>) {
        let done = self.scope.folders(cx, folder);
        // A folder gone into since does not show what was in the last one.
        self.walking = Some(cx.spawn(async move |this, cx| {
            let folders = done.await;
            _ = this.update(cx, |this, cx| {
                match folders {
                    Ok(f) => {
                        this.walk = Walk {
                            parent: f.parent,
                            children: f.children,
                        }
                    }
                    Err(e) => this.fault = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn go(&mut self, folder: String, window: &mut Window, cx: &mut Context<Self>) {
        self.folder
            .update(cx, |s, cx| s.set_value(folder.clone(), window, cx));
        self.walk_to(Some(folder), cx);
        self.look(cx);
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.looked.clone();
        let edit = match self.read_only {
            true => WorkspaceEdit::AddKnowledgeFolder(folder),
            false => WorkspaceEdit::AddFolder(folder),
        };
        let mut scope = self.scope.clone();
        let old = scope.id().clone();
        let left = self.left.clone();
        let added = scope.edit_workspace(cx, edit);
        self.busy = true;
        let this = cx.weak_entity();
        // Not the window's own task: the first folder makes a workspace, and pages are built anew.
        crate::spawn_window(window, cx, async move |cx| {
            let mut created = None;
            let done = async {
                if let Some(id) = added.await? {
                    if let Ok(ready) = cx.update(|_, cx| ready_workspace(&scope, id.clone(), cx)) {
                        scope = ready.await?;
                    }
                    created = Some(id);
                }
                for path in left {
                    let left = WorkspaceEdit::ExcludeRepo(path);
                    if let Ok(left) = cx.update(|_, cx| scope.edit_workspace(cx, left)) {
                        left.await?;
                    }
                }
                detached_core::error::Result::Ok(())
            };
            match done.await {
                Ok(()) => {
                    _ = this.update(cx, |this, cx| this.finish(cx));
                    if let Some(id) = created {
                        _ = cx.update(|_, cx| {
                            if Workspace::get(cx).scope().id() == &old {
                                select_workspace(&scope, id, cx);
                            }
                        });
                    }
                }
                Err(e) => crate::tell(&this, cx, e.to_string(), Self::fail),
            }
        })
        .detach();
        cx.notify();
    }

    fn clone_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = Self::written(&self.link, cx);
        let parent = Self::written(&self.parent, cx);
        let path = clone_path(&url, &parent);
        let scope = self.scope.clone();
        let old = scope.id().clone();
        let done = scope.edit_workspace(cx, WorkspaceEdit::Clone { url, parent });
        self.fault = None;
        self.busy = true;
        let handle = window.window_handle();
        kernel::spawn_entity(cx, async move |this, cx| {
            let id = match done.await {
                Ok(id) => id,
                Err(Error::Cancelled) => {
                    _ = this.update(cx, |this, cx| {
                        this.busy = false;
                        cx.notify();
                    });
                    return;
                }
                Err(e) => {
                    let why = format!("Could not clone {}: {e}", folder_name(&path));
                    return crate::tell(&this, cx, why, |this, _, cx| {
                        this.fail(&e.to_string(), cx)
                    });
                }
            };
            let ready = match id {
                Some(id) => {
                    let ready = cx.update(|cx| ready_workspace(&scope, id.clone(), cx));
                    match ready.await {
                        Ok(next) => Some((next, id)),
                        Err(e) => {
                            let why = format!("Could not clone {}: {e}", folder_name(&path));
                            return crate::tell(&this, cx, why, |this, _, cx| {
                                this.fail(&e.to_string(), cx)
                            });
                        }
                    }
                }
                None => None,
            };
            let asked = this.update(cx, |this, cx| this.finish(cx)).unwrap_or(false);
            if let Some((next, id)) = ready {
                _ = handle.update(cx, |_, _, cx| {
                    if Workspace::get(cx).scope().id() == &old {
                        select_workspace(&next, id, cx);
                    }
                });
            }
            if asked {
                _ = handle.update(cx, |_, window, cx| repository::open(&path, window, cx));
            }
        })
        .detach();
        cx.notify();
    }

    fn is_shown(&self, cx: &App) -> bool {
        self.page.upgrade().is_some_and(|page| {
            let shown = page.read(cx).add.as_ref().is_some_and(|(_, shown)| *shown);
            shown && crate::window::in_sight(page.entity_id(), cx)
        })
    }

    /// Takes the sheet away; whether it was there.
    fn finish(&mut self, cx: &mut Context<Self>) -> bool {
        self.busy = false;
        let shown = self.is_shown(cx);
        _ = self.page.update(cx, |page, cx| page.close_add(true, cx));
        shown
    }

    fn fail(&mut self, why: &str, cx: &mut Context<Self>) -> bool {
        (self.busy, self.fault) = (false, Some(why.to_owned()));
        cx.notify();
        self.is_shown(cx)
    }

    fn places(&self, cx: &mut Context<Self>) -> Vec<kit::patterns::ListRow> {
        let up = self.walk.parent.iter().map(|p| (p, "Up one folder"));
        let inside = self.walk.children.iter().map(|p| (p, folder_name(p)));
        up.chain(inside)
            .enumerate()
            .map(|(n, (path, name))| {
                let path = path.clone();
                list_row(("place", n), name.to_owned())
                    .leading(Icon::Folder)
                    .on_click(cx.listener(move |this, _, w, cx| this.go(path.clone(), w, cx)))
            })
            .collect()
    }

    /// The places in `found` that the search leaves, with their names in the folder.
    fn in_sight(&self, cx: &Context<Self>) -> Vec<(usize, String)> {
        let named = self.found.iter().enumerate().map(|(n, repo)| {
            let inside =
                any_path::inside_slashed(&repo.path, &self.looked).filter(|s| !s.is_empty());
            (n, inside.unwrap_or_else(|| repo.name.clone()))
        });
        let named: Vec<_> = named.collect();
        let found = fuzzy::filter(&named, &Self::written(&self.find, cx), |(_, name)| name);
        found.into_iter().map(|hit| hit.item.clone()).collect()
    }

    fn folder_part(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let local = self.scope.id().is_local();
        let choose = cx.listener(|this, _, w, cx| this.choose(this.folder.clone(), w, cx));
        let fault = self.fault.clone();
        let written = row()
            .items_start()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(field("add.folder", &self.folder, "Folder").fault(fault)),
            )
            .child(
                match local && (self.is_read(cx) || Self::written(&self.folder, cx).is_empty()) {
                    true => button("add.choose", "Choose…").on_click(choose),
                    false => button("add.look", "Look here")
                        .on_click(cx.listener(|this, _, _, cx| this.look(cx))),
                },
            );
        let read = self.is_read(cx);
        let found = if read { self.in_sight(cx) } else { Vec::new() };
        let none = found.is_empty();
        let found = found.into_iter().map(|(n, name)| {
            let path = self.found[n].path.clone();
            checkbox(("found", n), name)
                .checked(!self.left.contains(&path))
                .on_change(cx.processor(move |this, on, _, cx| {
                    match on {
                        true => this.left.remove(&path),
                        false => this.left.insert(path.clone()),
                    };
                    cx.notify();
                }))
        });
        let found = column().gap(space::SM).children(found);
        let found = (!none).then_some(found);
        let many = read && (self.found.len() > MANY || !Self::written(&self.find, cx).is_empty());
        let find = many.then(|| search("add.find", &self.find, FIND, cx));
        let said = match (self.looking.is_some(), !read || self.looked.is_empty()) {
            (true, _) => Some("Looking for repositories…"),
            (_, true) => None,
            _ if self.found.is_empty() => Some("No repositories in this folder yet."),
            _ if none => Some(NOT_FOUND),
            _ => None,
        };
        column()
            .gap(space::MD)
            .child(written)
            .when(!local, |d| d.children(self.places(cx)))
            .children(find)
            .children(said.map(|s| small(s).dim()))
            .children(found)
            .child(
                setting("add.read-only.row", "Read only")
                    .about("Agents read them and never write there")
                    .control(
                        toggle("add.read-only", "Read only")
                            .on(self.read_only)
                            .on_change(cx.processor(|this, on, _, cx| {
                                this.read_only = on;
                                cx.notify();
                            })),
                    ),
            )
    }

    fn link_part(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let to = clone_path(
            &Self::written(&self.link, cx),
            &Self::written(&self.parent, cx),
        );
        let ops = Activity::global(cx);
        let ops = ops.read(cx);
        let mut ops = ops.ops_in(self.scope.id());
        let op = ops.find(|op| op.label == CLONE && op.repo == to);
        let line = op.map(|op| match op.line.is_empty() {
            true => "Cloning…".to_owned(),
            false => op.line.clone(),
        });
        let choose = icon_button("add.choose-parent", Icon::Folder, "Choose a folder")
            .on_click(cx.listener(|this, _, w, cx| this.choose(this.parent.clone(), w, cx)));
        let parent = field("add.parent", &self.parent, "Where to clone").disabled(line.is_some());
        let part = |name: &'static str, field| {
            let name = small(name).dim();
            column().gap(space::XS).child(name).child(field)
        };
        column()
            .gap(space::MD)
            .child(part(
                "Link",
                field("add.link", &self.link, "Link")
                    .fault(self.fault.clone())
                    .disabled(line.is_some())
                    .into_any_element(),
            ))
            .child(part(
                "Where to clone",
                match self.scope.id().is_local() {
                    true => parent.trail(choose).into_any_element(),
                    false => parent.into_any_element(),
                },
            ))
            .children(line.map(|line| small(line).dim()))
    }

    fn main_act(&self, cx: &mut Context<Self>) -> Button {
        let read = self.is_read(cx);
        let ready = match self.by_link {
            true => [&self.link, &self.parent]
                .into_iter()
                .all(|s| !Self::written(s, cx).is_empty()),
            false => {
                let all_left = !self.found.is_empty() && self.left.len() == self.found.len();
                read && !self.looked.is_empty() && !all_left
            }
        };
        let ticked = if read {
            self.found.len() - self.left.len()
        } else {
            0
        };
        let seen = if read {
            self.in_sight(cx)
                .into_iter()
                .filter(|(n, _)| !self.left.contains(&self.found[*n].path))
                .count()
        } else {
            0
        };
        let label = match (self.by_link, ticked, ticked - seen) {
            (true, ..) => "Clone".into(),
            (_, 0, _) => "Add".into(),
            (_, n, 0) => format!("Add {n}"),
            (_, n, hidden) => format!("Add {n}, {hidden} not in sight"),
        };
        let unread = !self.by_link && !read && !Self::written(&self.folder, cx).is_empty();
        let why = (!ready).then_some(if unread {
            "Look in this folder first"
        } else {
            "Pick what to add first"
        });
        button("add.go", label)
            .main()
            .busy(self.busy)
            .disabled(self.busy)
            .grey(why)
            .on_click(cx.listener(|this, _, w, cx| match this.by_link {
                true => this.clone_link(w, cx),
                false => this.add(w, cx),
            }))
    }
}

/// The folder new clones go to: an added one, or the one the first repository is in.
fn beside_the_others(scope: &Scope, cx: &Context<Add>) -> String {
    let w = Workspace::get(cx);
    let settings = Settings::in_scope(cx, scope.id());
    let folders = settings
        .and_then(|s| s.workspaces.iter().find(|x| Some(x.id.as_str()) == w.id()))
        .map_or(&[][..], |x| &x.folders);
    let is_repo = |f: &&String| w.repos().iter().any(|r| r.path == **f);
    if let Some(folder) = folders.iter().find(|f| !is_repo(f)) {
        return folder.clone();
    }
    if let Some(repo) = folders.first() {
        let up = any_path::dir_name(repo);
        return if up.is_empty() {
            repo.clone()
        } else {
            up.to_owned()
        };
    }
    let home = scope.id().is_local().then(std::env::home_dir).flatten();
    home.map_or_else(String::new, |h| h.to_string_lossy().into_owned())
}

impl Render for Add {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page.clone();
        let body = match self.by_link {
            true => self.link_part(cx),
            false => self.folder_part(cx),
        };
        let first = match self.by_link {
            true => &self.link,
            false => &self.folder,
        };
        sheet("add.sheet", "Add repositories", move |_, cx| {
            _ = page.update(cx, |page, cx| page.close_add(false, cx));
        })
        .first(&first.focus_handle(cx))
        .child(
            segmented("add.from", "From", ["A folder", "A link"])
                .picked(self.by_link as usize)
                .disabled(self.busy)
                .on_pick(cx.processor(|this, n, _, cx| {
                    (this.by_link, this.fault) = (n == 1, None);
                    cx.notify();
                })),
        )
        .child(body)
        .when(self.busy && self.by_link, |s| {
            s.child(small("It goes on when this window is closed.").tone(Tone::Faint))
        })
        .act(self.main_act(cx))
    }
}
