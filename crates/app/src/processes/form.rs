//! The process definition form and the suggestions for a check.

use detached_core::processes::{Definition, gate, scripts::Candidate};
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, Focusable, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    prelude::FluentBuilder,
};
use kernel::proc::Edit;
use kit::Tone;
use kit::basis::{code, column, raised, row, small, tiny, title};
use kit::controls::{FieldEvent, FieldState, button, field, select, tip};
use kit::tokens::space;

use super::{Processes, tracked};

pub(super) struct Form {
    /// The definition it changes; None defines a new one.
    pub editing: Option<Definition>,
    pub name: Entity<FieldState>,
    pub conflict: Option<String>,
    _input_changes: Vec<Subscription>,
    command: Entity<FieldState>,
    folder: Entity<FieldState>,
    ready: Entity<FieldState>,
    /// "" is no profile.
    pub profile: String,
    /// Shows the fields few processes need.
    more: bool,
    pub saving: bool,
}

impl Form {
    pub(super) fn title(&self) -> impl IntoElement + use<> {
        let name = self.editing.as_ref().map(|d| d.name.clone());
        let words = match &name {
            Some(name) => format!("Edit {name}"),
            None => "New process".into(),
        };
        tracked("processes.editing")
            .aria_label(name.unwrap_or_default())
            .min_w_0()
            .tooltip(tip(words.clone()))
            .child(title(words))
    }

    /// What it says now.
    pub(super) fn definition(&self, cx: &App) -> Definition {
        let text = |i: &Entity<FieldState>| i.read(cx).value().trim().to_string();
        let some = |s: String| Some(s).filter(|s| !s.is_empty());
        let old = self.editing.as_ref();
        Definition {
            name: old.map_or_else(|| text(&self.name), |d| d.name.clone()),
            command: text(&self.command),
            folder: text(&self.folder),
            profile: some(self.profile.clone()),
            ready: some(text(&self.ready)),
            agents: old.map(|d| d.agents).unwrap_or_default(),
        }
    }

    fn valid(&self, cx: &App) -> bool {
        let given = |field: &Entity<FieldState>| !field.read(cx).value().trim().is_empty();
        given(&self.command) && (self.editing.is_some() || given(&self.name))
    }
}

impl Processes {
    /// Opens the form on `def`, or on a new process; one closed with Escape comes back as it was.
    pub(super) fn edit(
        &mut self,
        def: Option<Definition>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preview = None;
        if let Some(d) = &def {
            self.selected = Some(d.name.clone());
        }
        let form = self.draft.take().filter(|f| f.editing == def);
        let form = form.unwrap_or_else(|| Self::blank(def, window, cx));
        let first = match form.editing {
            Some(_) => &form.command,
            None => &form.name,
        };
        window.focus(&first.read(cx).focus_handle(cx), cx);
        self.form = Some(form);
        self.error = None;
        cx.notify();
    }

    fn add_check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.draft = None;
        self.edit(None, window, cx);
        if let Some(form) = &self.form {
            (form.name).update(cx, |name, cx| name.set_value(gate::NAME, window, cx));
            window.focus(&form.command.read(cx).focus_handle(cx), cx);
        }
    }

    fn blank(def: Option<Definition>, window: &mut Window, cx: &mut Context<Self>) -> Form {
        let d = def.clone().unwrap_or_default();
        let mut make = |value: &str, hint: &'static str, cx: &mut Context<Self>| {
            let value = value.to_string();
            cx.new(|cx| {
                FieldState::new(window, cx)
                    .placeholder(hint)
                    .default_value(value)
            })
        };
        let name = make(&d.name, "Example: web", cx);
        let command = make(&d.command, "Example: npm run dev", cx);
        let folder = make(&d.folder, "Repository root", cx);
        let ready = make(
            d.ready.as_deref().unwrap_or_default(),
            "Example: Local:.*http",
            cx,
        );
        let fields = [&name, &command, &folder, &ready];
        let input_changes = fields.map(|field| {
            cx.subscribe(field, |this, field, event: &FieldEvent, cx| {
                match event {
                    FieldEvent::Change => {
                        if let Some(f) = this.form.as_mut().filter(|f| f.name == field) {
                            f.conflict = None;
                        }
                    }
                    FieldEvent::PressEnter { .. } => this.submit(cx),
                    _ => return,
                }
                cx.notify();
            })
        });
        Form {
            more: d.ready.is_some() || d.profile.is_some(),
            editing: def,
            name,
            conflict: None,
            saving: false,
            _input_changes: input_changes.into(),
            command,
            folder,
            ready,
            profile: d.profile.unwrap_or_default(),
        }
    }

    pub(super) fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.form.as_ref().filter(|f| f.valid(cx)) else {
            return;
        };
        let def = f.definition(cx);
        if let Some(was) = f.editing.clone() {
            self.save(def, was, cx);
        } else {
            let name = def.name.clone();
            self.edit_process(Edit::Create { name, def }, true, cx);
        }
    }

    fn profile_select(&self, current: &str, cx: &Context<Self>) -> AnyElement {
        let mut options = vec![String::new()];
        let mut profiles = self.profiles(cx);
        if !current.is_empty() {
            profiles.entry(current.to_owned()).or_default();
        }
        options.extend(profiles.into_keys());
        let labels: Vec<SharedString> = options
            .iter()
            .map(|p| {
                if p.is_empty() {
                    "No env profile".into()
                } else {
                    p.clone().into()
                }
            })
            .collect();
        let picked = options.iter().position(|p| p == current).or(Some(0));
        let this = cx.weak_entity();
        select("processes.profile", "Environment profile", labels)
            .picked(picked)
            .on_pick(move |ix, _, cx| {
                if let Some(chosen) = options.get(ix).cloned() {
                    this.update(cx, |this, cx| {
                        if let Some(form) = &mut this.form {
                            form.profile = chosen;
                            cx.notify();
                        }
                    })
                    .ok();
                }
            })
            .into_any_element()
    }

    fn conflict_row(&self, name: &str, cx: &mut Context<Self>) -> AnyElement {
        let existing = self.defs.as_ref().and_then(|defs| {
            let defs = defs.read(cx);
            if defs.loading() || defs.error.is_some() {
                return None;
            }
            let entry = defs.value.as_ref()?.iter().find(|e| e.name == name)?;
            entry.def.as_ref().ok().cloned()
        });
        let message = format!("A process named \"{name}\" already exists. Choose another name.");
        row()
            .flex_wrap()
            .gap(space::SM)
            .child(
                tracked("processes.name-conflict")
                    .flex_1()
                    .min_w_0()
                    .aria_label(message.clone())
                    .child(tiny(message).tone(Tone::Waits).wraps()),
            )
            .when_some(existing, |r, def| {
                r.child(
                    button("processes.edit-existing", "Edit existing")
                        .disabled(self.form.as_ref().is_some_and(|f| f.saving))
                        .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| {
                            this.edit(Some(def.clone()), w, cx);
                        })),
                )
            })
            .into_any_element()
    }

    pub(super) fn editor(
        &self,
        f: &Form,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<AnyElement>) {
        let labeled_field = |state: &Entity<FieldState>, id: &'static str, label: &'static str| {
            column()
                .w_full()
                .gap(space::XS)
                .child(small(label).dim())
                .child(field(id, state, label))
        };
        let name = (f.editing.is_none()).then(|| labeled_field(&f.name, "processes.name", "Name"));
        let rare = match f.more {
            true => self.rare(f, cx),
            false => {
                let more = button("processes.more", "More").quiet();
                let more = more.tip("Its environment, and when it is ready");
                let more = more.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if let Some(form) = &mut this.form {
                        form.more = true;
                        cx.notify();
                    }
                }));
                row().child(more).into_any_element()
            }
        };
        let body = tracked("processes.form")
            .flex()
            .flex_col()
            .w_full()
            .gap(space::MD)
            .children(name)
            .when_some(f.conflict.as_deref(), |d, name| {
                d.child(self.conflict_row(name, cx))
            })
            .child(labeled_field(&f.command, "processes.command", "Command"))
            .child(labeled_field(&f.folder, "processes.folder", "Folder"))
            .child(rare)
            .into_any_element();
        let footer = row()
            .flex_wrap()
            .justify_end()
            .gap(space::SM)
            .child(
                button("processes.cancel", "Cancel")
                    .quiet()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        (this.form, this.error) = (None, None);
                        cx.notify();
                    })),
            )
            .child(
                button("processes.save", "Save")
                    .main()
                    .disabled(
                        f.saving
                            || f.editing
                                .as_ref()
                                .is_some_and(|d| self.busy.contains(&d.name)),
                    )
                    .grey((!f.valid(cx)).then_some("Fill in what it needs first"))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.submit(cx))),
            )
            .into_any_element();
        (body, Some(footer))
    }

    fn rare(&self, f: &Form, cx: &Context<Self>) -> AnyElement {
        column()
            .w_full()
            .gap(space::MD)
            .child(
                column()
                    .w_full()
                    .gap(space::XS)
                    .child(small("Environment profile").dim())
                    .child(self.profile_select(&f.profile, cx)),
            )
            .child(
                column()
                    .w_full()
                    .gap(space::XS)
                    .child(small("Ready when it prints").dim())
                    .child(field("processes.ready", &f.ready, "Ready when it prints"))
                    .child(tiny("A regular expression, tried on each line.").dim()),
            )
            .into_any_element()
    }

    fn check_preview(
        &self,
        repo: &str,
        candidate: &Candidate,
        cx: &mut Context<Self>,
    ) -> (AnyElement, AnyElement) {
        let cwd = detached_core::any_path::join(repo, &candidate.folder);
        let folder_text = format!("Working directory · {cwd}");
        let script_text = format!("Package script · {}", candidate.script);
        let candidate = candidate.clone();
        let card = column()
            .w_full()
            .gap(space::XS)
            .child(
                tracked("processes.check.command")
                    .aria_label(candidate.command.clone())
                    .child(code(candidate.command.clone()).wraps()),
            )
            .child(
                tracked("processes.check.folder")
                    .aria_label(folder_text.clone())
                    .child(small(folder_text).dim().wraps()),
            )
            .child(
                tracked("processes.check.script")
                    .aria_label(script_text.clone())
                    .child(small(script_text).dim().wraps()),
            )
            .child(
                tiny("Agents run it too, where they may work.")
                    .dim()
                    .wraps(),
            )
            .into_any_element();
        let footer = row()
            .flex_wrap()
            .justify_end()
            .gap(space::SM)
            .child(
                button("processes.check.cancel", "Cancel")
                    .quiet()
                    .disabled(self.busy.contains(gate::NAME))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.preview = None;
                        this.error = None;
                        cx.notify();
                    })),
            )
            .child(
                button("processes.check.save", "Use as the check")
                    .main()
                    .disabled(self.busy.contains(gate::NAME))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.selected = Some(gate::NAME.into());
                        this.edit_process(Edit::CreateCheck(candidate.clone()), true, cx);
                    })),
            )
            .into_any_element();
        (card, footer)
    }

    pub(super) fn check_setup(
        &self,
        repo: &str,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<AnyElement>) {
        let missing = "No check. Finished work goes on unchecked.";
        let body = raised(cx).w_full().gap(space::SM).child(
            tracked("processes.check.missing")
                .aria_label(missing)
                .child(small(missing).strong().wraps()),
        );
        if let Some(candidate) = &self.preview {
            let (card, footer) = self.check_preview(repo, candidate, cx);
            return (body.child(card).into_any_element(), Some(footer));
        }
        let add = |label: &'static str, cx: &Context<Self>| {
            let add = button("processes.check.add", label)
                .on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.add_check(w, cx)));
            row().child(add)
        };
        let scripts = self.scripts.as_ref().map(|s| s.read(cx));
        if let Some(why) = scripts.and_then(|s| s.error.as_ref()) {
            let text = format!("Could not read package scripts: {why}");
            return (
                body.child(small(text).dim().wraps())
                    .child(add("Add a check", cx))
                    .into_any_element(),
                None,
            );
        }
        let Some(scripts) = scripts.and_then(|s| s.value.as_ref()) else {
            return (
                body.child(small("Reading package scripts…").dim())
                    .child(add("Add a check", cx))
                    .into_any_element(),
                None,
            );
        };
        let (how, label) = match scripts.is_empty() {
            true => (
                "A check is a command that says whether the work is good, such as the tests.",
                "Add a check",
            ),
            false => (
                "Pick the command that says whether the work is good.",
                "Another command",
            ),
        };
        let body = body.child(small(how).dim().wraps());
        let body = body.children(scripts.iter().enumerate().map(|(i, candidate)| {
            let folder = if candidate.folder.is_empty() {
                "."
            } else {
                &candidate.folder
            };
            let label = format!("{} · {folder}", candidate.command);
            let candidate = candidate.clone();
            row()
                .min_w_0()
                .child(
                    tracked(("processes.check.candidate", i))
                        .flex_1()
                        .min_w_0()
                        .tooltip(tip(label.clone()))
                        .aria_label(label.clone())
                        .child(code(label)),
                )
                .child(
                    button(("processes.check.preview", i), "Preview")
                        .disabled(self.busy.contains(gate::NAME))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.preview = Some(candidate.clone());
                            cx.notify();
                        })),
                )
        }));
        (body.child(add(label, cx)).into_any_element(), None)
    }
}
