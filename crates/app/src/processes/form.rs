//! The process definition form and the check-gate setup suggestions.

use detached_core::processes::{Agents, Definition, gate, scripts::Candidate};
use gpui_kit::{
    AnyElement, AppContext, ClickEvent, Context, Entity, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, prelude::FluentBuilder,
};
use kernel::proc::Edit;
use kit::Tone;
use kit::basis::{code, column, heading, raised, row, small, tiny};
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
}

impl Processes {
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
        let conflict = cx.subscribe(&name, |this, _, event: &FieldEvent, cx| {
            if matches!(event, FieldEvent::Change) {
                if let Some(f) = &mut this.form {
                    f.conflict = None;
                }
                cx.notify();
            }
        });
        let command_changes = cx.subscribe(&command, |_, _, event: &FieldEvent, cx| {
            if matches!(event, FieldEvent::Change) {
                cx.notify();
            }
        });
        self.form = Some(Form {
            editing: def,
            name,
            conflict: None,
            _input_changes: vec![conflict, command_changes],
            command,
            folder,
            ready,
            profile: d.profile.unwrap_or_default(),
        });
        self.error = None;
        cx.notify();
    }

    pub(super) fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.form else { return };
        let text = |i: &Entity<FieldState>| i.read(cx).value().trim().to_string();
        let some = |s: String| Some(s).filter(|s| !s.is_empty());
        let old = f.editing.as_ref();
        let def = Definition {
            name: old.map_or_else(|| text(&f.name), |d| d.name.clone()),
            command: text(&f.command),
            folder: text(&f.folder),
            profile: some(f.profile.clone()),
            ready: some(text(&f.ready)),
            agents: old.map_or(Agents::Off, |d| d.agents),
        };
        if old.is_some() {
            self.save(def, cx);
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
                        .disabled(self.busy)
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
        let valid = !f.command.read(cx).value().trim().is_empty()
            && (f.editing.is_some() || !f.name.read(cx).value().trim().is_empty());
        let name_block = match &f.editing {
            Some(d) => tracked("processes.editing")
                .aria_label(d.name.clone())
                .child(heading(d.name.clone()))
                .into_any_element(),
            None => labeled_field(&f.name, "processes.name", "Name").into_any_element(),
        };
        let body = tracked("processes.form")
            .flex()
            .flex_col()
            .w_full()
            .gap(space::MD)
            .child(name_block)
            .when_some(f.conflict.as_deref(), |d, name| {
                d.child(self.conflict_row(name, cx))
            })
            .child(labeled_field(&f.command, "processes.command", "Command"))
            .child(labeled_field(&f.folder, "processes.folder", "Folder"))
            .child(
                column()
                    .w_full()
                    .gap(space::XS)
                    .child(small("Environment profile").dim())
                    .child(self.profile_select(&f.profile, cx)),
            )
            .child(labeled_field(
                &f.ready,
                "processes.ready",
                "Readiness pattern",
            ))
            .child(
                tiny(
                    "Optional regular expression. The process is ready when an output line matches it.",
                )
                .dim()
                .wraps(),
            )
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
                    .disabled(!valid || self.busy)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.submit(cx))),
            )
            .into_any_element();
        (body, Some(footer))
    }

    fn check_preview(
        &self,
        repo: &str,
        candidate: &Candidate,
        cx: &mut Context<Self>,
    ) -> (AnyElement, AnyElement) {
        let cwd = std::path::Path::new(repo).join(&candidate.folder);
        let folder_text = format!("Working directory · {}", cwd.display());
        let script_text = format!("Package script · {}", candidate.script);
        let candidate = candidate.clone();
        let card = raised(cx)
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
                tiny("Saving grants agents Start access to this command on a trusted checkout.")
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
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.preview = None;
                        this.error = None;
                        cx.notify();
                    })),
            )
            .child(
                button("processes.check.save", "Define check")
                    .main()
                    .disabled(self.busy)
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
        empty: bool,
        repo: &str,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<AnyElement>) {
        let body = tracked("processes.check.setup")
            .flex()
            .flex_col()
            .w_full()
            .gap(space::SM)
            .when(empty, |d| {
                d.child(
                    tracked("processes.empty")
                        .aria_label("No processes defined.")
                        .child(small("No processes defined.").dim()),
                )
            })
            .child(
                tracked("processes.check.missing")
                    .aria_label("Gate unavailable. Define a process named check.")
                    .child(
                        small("Gate unavailable. Define a process named check.")
                            .strong()
                            .wraps(),
                    ),
            )
            .child(tiny(repo.to_owned()).faint());
        if let Some(candidate) = &self.preview {
            let (card, footer) = self.check_preview(repo, candidate, cx);
            return (body.child(card).into_any_element(), Some(footer));
        }
        let scripts = self.scripts.as_ref().map(|s| s.read(cx));
        if let Some(why) = scripts.and_then(|s| s.error.as_ref()) {
            let text = format!("Could not read package scripts: {why}");
            return (
                body.child(small(text).dim().wraps()).into_any_element(),
                None,
            );
        }
        let Some(scripts) = scripts.and_then(|s| s.value.as_ref()) else {
            return (
                body.child(small("Reading package scripts…").dim())
                    .into_any_element(),
                None,
            );
        };
        if scripts.is_empty() {
            return (
                body.child(
                    small(
                        "No check command to suggest from package.json. Use New to enter a command.",
                    )
                    .dim()
                    .wraps(),
                )
                .into_any_element(),
                None,
            );
        }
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
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.preview = Some(candidate.clone());
                            cx.notify();
                        })),
                )
        }));
        (body.into_any_element(), None)
    }
}
