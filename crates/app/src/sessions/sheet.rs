//! The sheet that makes a mission of worktrees there are already.

use std::collections::HashMap;

use detached_core::sessions::Candidate;
use gpui_kit::{
    AnyView, App, AppContext, Context, Div, Entity, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, StatefulInteractiveElement, Styled, Task, WeakEntity, Window, div,
    prelude::FluentBuilder,
};
use kernel::calls::{EditSession, Scope};
use kernel::own::{owned, set_own};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{column, row, small, spinner_in, tiny};
use kit::controls::{FieldEvent, FieldState, button, checkbox, field, tip};
use kit::patterns::{banner, sheet};
use kit::tokens::{BOX, ICON_SMALL, space};

pub(super) fn overlay(window: &mut Window, cx: &mut App) -> AnyView {
    let sheet = cx.new(|cx: &mut Context<Sheet>| {
        let name = cx.new(|cx| FieldState::new(window, cx).placeholder("Mission name"));
        cx.subscribe_in(
            &name,
            window,
            |s: &mut Sheet, _, e: &FieldEvent, window, cx| match e {
                FieldEvent::PressEnter { .. } => s.submit(window, cx),
                _ => cx.notify(),
            },
        )
        .detach();
        Sheet { name, form: None }
    });
    set_own(sheet.downgrade(), cx);
    sheet.into()
}

pub(super) fn adopt(window: &mut Window, cx: &mut App) {
    let w = Workspace::get(cx);
    if w.id().is_none() {
        return;
    }
    let scope = w.scope().clone();
    if let Some(sheet) = owned::<WeakEntity<Sheet>>(cx).and_then(WeakEntity::upgrade) {
        sheet.update(cx, |s, cx| s.open(scope, window, cx));
    }
}

struct Sheet {
    name: Entity<FieldState>,
    form: Option<Form>,
}

struct Form {
    scope: Scope,
    rows: Vec<Candidate>,
    selected: HashMap<String, String>,
    error: Option<String>,
    saving: bool,
    load: Option<Task<()>>,
}

impl Form {
    /// Whether there is, or may still be, a worktree to take.
    fn can_pick(&self) -> bool {
        self.load.is_some() || self.rows.iter().any(|tree| tree.refusal.is_none())
    }
}

impl Sheet {
    fn open(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.as_ref().is_some_and(|f| f.saving) {
            return;
        }
        self.name
            .update(cx, |input, cx| input.set_value("", window, cx));
        let candidates = scope.worktree_candidates(cx, None);
        let load = cx.spawn(async move |this, cx| {
            let result = candidates.await;
            _ = this.update(cx, |s, cx| {
                if let Some(f) = &mut s.form {
                    match result {
                        Ok(rows) => f.rows = rows,
                        Err(e) => f.error = Some(e.to_string()),
                    }
                    f.load = None;
                }
                cx.notify();
            });
        });
        self.form = Some(Form {
            scope,
            rows: vec![],
            selected: HashMap::new(),
            error: None,
            saving: false,
            load: Some(load),
        });
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.form.as_ref().is_some_and(|f| !f.saving) {
            self.form = None;
            cx.notify();
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_mut() else {
            return;
        };
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() || form.saving || form.selected.is_empty() {
            return;
        }
        form.saving = true;
        form.error = None;
        let scope = form.scope.clone();
        let edit = EditSession::Adopt {
            name,
            paths: form.selected.values().cloned().collect(),
        };
        let work = scope.edit_session(cx, edit);
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let done = work.await;
            _ = this.update_in(cx, |s, window, cx| {
                match done {
                    Ok(set) => {
                        s.form = None;
                        if Workspace::get(cx).scope().id() == scope.id()
                            && let Some(set) = set
                        {
                            Workspace::global(cx).update(cx, |w, cx| {
                                w.select_saved_session(scope.id(), &set.id, cx)
                            });
                            crate::files::show_tree(window, cx);
                        }
                    }
                    Err(e) => {
                        if let Some(f) = &mut s.form {
                            f.error = Some(e.to_string());
                            f.saving = false;
                        }
                        kernel::activity::say(e.to_string(), true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let here = Workspace::get(cx).scope().id().clone();
        let Some(form) = self.form.as_ref().filter(|form| *form.scope.id() == here) else {
            return div().into_any_element();
        };
        let n = form.selected.len();
        let unnamed = self.name.read(cx).value().trim().is_empty();
        let this = cx.weak_entity();
        let close = move |_: &mut Window, cx: &mut App| {
            _ = this.update(cx, |s, cx| s.close(cx));
        };
        sheet("sessions.sheet", "Adopt worktrees", close)
            .first(&self.name.focus_handle(cx))
            .child(field("sessions.name", &self.name, "Mission name"))
            .child(
                small("Makes a mission of worktrees you already have. Each keeps its branch.")
                    .dim()
                    .wraps(),
            )
            .child(self.found(form, cx))
            .children(
                form.error
                    .clone()
                    .map(|e| banner("sessions.error", e).tone(Tone::Bad)),
            )
            .act(
                button("sessions.cancel", "Cancel")
                    .quiet()
                    .disabled(form.saving)
                    .on_click(cx.listener(|s, _, _, cx| s.close(cx))),
            )
            .when(form.can_pick(), |sheet| {
                sheet.act(
                    button("sessions.submit", "Make mission")
                        .main()
                        .busy(form.saving)
                        .disabled(unnamed || n == 0)
                        .when(unnamed, |b| b.tip("Give it a name first"))
                        .when(n == 0, |b| b.tip("Pick a folder first"))
                        .on_click(cx.listener(|s, _, window, cx| s.submit(window, cx))),
                )
            })
            .into_any_element()
    }
}

impl Sheet {
    fn found(&self, form: &Form, cx: &Context<Self>) -> Div {
        let (free, taken): (Vec<_>, Vec<_>) = form.rows.iter().partition(|r| r.refusal.is_none());
        let none = free.is_empty() && form.error.is_none();
        let why = taken.iter().filter_map(|tree| {
            let why = tree.refusal.as_ref()?;
            Some(format!("{}: {why}", named(tree)))
        });
        let why = why.collect::<Vec<_>>().join("\n");
        let rest = (!taken.is_empty()).then(|| {
            div()
                .id("sessions.taken")
                .tooltip(tip(why))
                .child(small(format!("{} more cannot be taken", taken.len())).faint())
        });
        let d = column().gap(space::SM);
        match form.load.is_some() {
            true => d.child(
                row()
                    .child(spinner_in(ICON_SMALL, Tone::Runs.color(cx)))
                    .child(small("Looking for worktrees…").dim()),
            ),
            false if none => d
                .child(small("No worktrees here to adopt.").dim())
                .children(rest),
            false => {
                let rows = free.into_iter().enumerate();
                d.children(rows.map(|(i, tree)| candidate(i, tree, form, cx)))
                    .children(rest)
            }
        }
    }

    /// One worktree of a repository at most.
    fn pick(&mut self, repo: &str, path: &str, on: bool, cx: &mut Context<Self>) {
        if let Some(f) = &mut self.form {
            match on {
                true => f.selected.insert(repo.into(), path.into()),
                false => f.selected.remove(repo),
            };
        }
        cx.notify();
    }
}

fn named(tree: &Candidate) -> String {
    let branch = tree.branch.as_deref().unwrap_or("no branch");
    format!("{} · {branch}", tree.name)
}

fn candidate(i: usize, tree: &Candidate, form: &Form, cx: &Context<Sheet>) -> Div {
    let state = match tree.changes {
        None => "Its state cannot be read".into(),
        Some(0) => "No changes".into(),
        Some(n) => crate::repos::status::not_committed(n),
    };
    let (repo, path) = (tree.repo.clone(), tree.path.clone());
    let sheet = cx.entity();
    let name = checkbox(("sessions.candidate", i), named(tree))
        .checked(form.selected.get(&tree.repo) == Some(&tree.path))
        .disabled(form.saving)
        .on_change(move |on, _, cx| sheet.update(cx, |s, cx| s.pick(&repo, &path, on, cx)));
    let path = crate::util::shown_path(&tree.path, form.scope.id().is_local());
    let about = column()
        .pl(BOX + space::SM)
        .gap_0()
        .child(tiny(path).dim().wraps())
        .child(tiny(state).dim());
    column().gap_0().child(name).child(about)
}
