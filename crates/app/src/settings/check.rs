//! The command a repository's finished work has to pass, a row of its page.

use detached_core::processes::scripts::Candidate;
use detached_core::processes::{Agents, Definition, Entry, gate};
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div,
};
use kernel::calls::Scope;
use kernel::proc::{self, Edit};
use kernel::resource::Interest;
use kit::Tone;
use kit::basis::{column, row};
use kit::controls::{FieldEvent, FieldState, button, field};
use kit::patterns::{setting, settings};
use kit::tokens::space;

use super::notice_failure;

pub(super) struct Check {
    scope: Scope,
    repo: String,
    defs: Interest<Vec<Entry>>,
    scripts: Interest<Vec<Candidate>>,
    writing: Option<Entity<FieldState>>,
}

impl Check {
    pub(super) fn new(scope: Scope, repo: String, cx: &mut Context<Self>) -> Self {
        let defs = proc::definitions_in(cx, scope.clone(), &repo);
        let scripts = proc::check_scripts(cx, scope.clone(), &repo);
        Self {
            defs: Interest::view(defs, cx),
            scripts: Interest::view(scripts, cx),
            scope,
            repo,
            writing: None,
        }
    }

    fn write(&mut self, now: &str, window: &mut Window, cx: &mut Context<Self>) {
        let field = cx.new(|cx| {
            FieldState::new(window, cx)
                .placeholder("Example: make check")
                .default_value(now.to_owned())
        });
        cx.subscribe(&field, |check, _, e: &FieldEvent, cx| match e {
            FieldEvent::PressEnter { .. } => check.apply(cx),
            FieldEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        field.update(cx, |f, cx| f.focus(window, cx));
        self.writing = Some(field);
        cx.notify();
    }

    fn entry<'a>(&self, cx: &'a Context<Self>) -> Option<&'a Entry> {
        let defs = self.defs.read(cx).value.as_ref()?;
        defs.iter().find(|e| e.name == gate::NAME)
    }

    fn now(&self, cx: &Context<Self>) -> Option<Definition> {
        self.entry(cx)?.def.as_ref().ok().cloned()
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let typed = self.writing.as_ref().map(|f| f.read(cx).value());
        let command = typed.unwrap_or_default().trim().to_owned();
        if !command.is_empty() {
            let folder = self.now(cx).map(|d| d.folder).unwrap_or_default();
            self.set(command, folder, cx);
        }
    }

    fn set(&mut self, command: String, folder: String, cx: &mut Context<Self>) {
        let def = Definition {
            command,
            folder,
            agents: Agents::Start,
            ..self.now(cx).unwrap_or_default()
        };
        let name = gate::NAME.to_owned();
        let edit = match self.entry(cx) {
            Some(_) => Edit::Save { name, def },
            None => Edit::Create { name, def },
        };
        self.edit(edit, cx);
    }

    fn edit(&mut self, edit: Edit, cx: &mut Context<Self>) {
        self.writing = None;
        cx.notify();
        notice_failure(self.scope.edit_process(cx, self.repo.clone(), edit), cx);
    }

    fn form(&self, writing: &Entity<FieldState>, cx: &Context<Self>) -> impl IntoElement + use<> {
        let empty = writing.read(cx).value().trim().is_empty();
        let scripts = self.scripts.read(cx).value.as_deref().unwrap_or_default();
        let scripts = scripts.iter().enumerate().map(|(n, script)| {
            let place = match script.folder.is_empty() {
                true => script.command.clone(),
                false => format!("{} in {}", script.command, script.folder),
            };
            let script = script.clone();
            button(("project.check.script", n), place)
                .quiet()
                .on_click(cx.listener(move |check, _, _, cx| {
                    check.set(script.command.clone(), script.folder.clone(), cx);
                }))
        });
        let remove = self.entry(cx).map(|_| {
            button("project.check.remove", "Remove")
                .quiet()
                .on_click(cx.listener(|check, _, _, cx| {
                    check.edit(Edit::Delete(gate::NAME.into()), cx);
                }))
        });
        let command = row()
            .gap(space::SM)
            .child(div().flex_1().min_w_0().child(field(
                "project.check.command",
                writing,
                "Command",
            )))
            .children(remove)
            .child(
                button("project.check.cancel", "Cancel")
                    .quiet()
                    .on_click(cx.listener(|check, _, _, cx| {
                        check.writing = None;
                        cx.notify();
                    })),
            )
            .child(
                button("project.check.save", "Use it")
                    .main()
                    .disabled(empty)
                    .on_click(cx.listener(|check, _, _, cx| check.apply(cx))),
            );
        column()
            .gap(space::SM)
            .pb(space::MD)
            .child(command)
            .child(row().flex_wrap().gap(space::XS).children(scripts))
    }
}

impl Render for Check {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entry = self.entry(cx);
        let (line, tone) = match entry.map(|e| &e.def) {
            None => ("None. Finished work goes on unchecked".into(), Tone::Dim),
            Some(Err(why)) => (why.clone(), Tone::Waits),
            Some(Ok(def)) if def.agents != Agents::Start => {
                let line = format!("{}, but agents may not start it", def.command);
                (line, Tone::Waits)
            }
            Some(Ok(def)) => (def.command.clone(), Tone::Dim),
        };
        let name = if entry.is_some() { "Change" } else { "Set up" };
        let now = self.now(cx).map(|d| d.command).unwrap_or_default();
        let change = button("project.check.change", name)
            .on_click(cx.listener(move |check, _, window, cx| check.write(&now, window, cx)));
        let row = setting("project.check", "Check")
            .about("Agents run it before finished work goes on")
            .says("project.check.state", line)
            .tone(tone);
        settings().child(match &self.writing {
            Some(writing) => row.under(self.form(writing, cx)),
            None => row.control(change),
        })
    }
}
