//! The small place where variables get their values.

use detached_core::plugins::files::{Keep, ReadResult, VariableState};
use gpui_kit::{
    AppContext, Bounds, Context, Entity, EventEmitter, Focusable, IntoElement, ParentElement,
    Pixels, Render, SharedString, Styled, Subscription, Window, div,
};
use kit::Tone;
use kit::basis::{code, column, heading, row, scroll, small, tiny};
use kit::controls::{FieldEvent, FieldState, button, field, float_by, toggle};
use kit::fmt::count;
use kit::tokens::{TIP, height, space};

use super::environments;
use super::variables::{find, is_missing, maker, sounds_secret};

pub(in crate::files) enum FillEvent {
    Close,
    Pick(String),
    Keep(Vec<Filled>),
    /// Runs the mark that makes the variable.
    Run(u32),
}

/// What was typed for a variable. Not `Debug`: the value may be a secret.
#[derive(Clone)]
pub(in crate::files) struct Filled {
    pub name: String,
    pub value: String,
    pub to: Keep,
}

struct Entry {
    name: String,
    typed: Entity<FieldState>,
    secret: bool,
    _typed: Subscription,
}

struct Made {
    name: String,
    by: SharedString,
    line: u32,
    value: Option<String>,
}

pub(in crate::files) struct Fill {
    at: Bounds<Pixels>,
    entries: Vec<Entry>,
    made: Option<Made>,
    environment: Option<String>,
    environments: Vec<String>,
    /// The line of the mark that waits for the values.
    then: Option<u32>,
    saving: bool,
    fault: Option<SharedString>,
}

impl EventEmitter<FillEvent> for Fill {}

impl Fill {
    pub(in crate::files) fn new(
        read: &ReadResult,
        names: &[String],
        (at, then): (Bounds<Pixels>, Option<u32>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let made = match names {
            [name] => find(read, name).and_then(|v| {
                Some(Made {
                    name: name.clone(),
                    by: maker(read, v)?.into(),
                    line: v.from?,
                    value: v.text.clone(),
                })
            }),
            _ => None,
        };
        let entries = match made {
            Some(_) => Vec::new(),
            None => names
                .iter()
                .map(|name| Entry::new(read, name, window, cx))
                .collect(),
        };
        Self {
            at,
            entries,
            made,
            environment: None,
            environments: Vec::new(),
            then,
            saving: false,
            fault: None,
        }
    }

    pub(in crate::files) fn then(&self) -> Option<u32> {
        self.then
    }

    pub(in crate::files) fn set_environments(
        &mut self,
        picked: Option<String>,
        all: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        (self.environment, self.environments) = (picked, all);
        cx.notify();
    }

    /// Takes a new reading: the value a run made, and without what a newly picked environment has;
    /// false when a run waits for nothing more.
    pub(in crate::files) fn still_lacks(
        &mut self,
        read: &ReadResult,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(made) = &mut self.made {
            made.value = find(read, &made.name).and_then(|v| v.text.clone());
            cx.notify();
        }
        if self.then.is_some() && !self.saving {
            self.entries.retain(|entry| is_missing(read, &entry.name));
            cx.notify();
        }
        self.then.is_none() || !self.entries.is_empty()
    }

    pub(in crate::files) fn fail(&mut self, fault: String, cx: &mut Context<Self>) {
        self.saving = false;
        self.fault = Some(fault.into());
        cx.notify();
    }

    fn is_filled(&self, cx: &Context<Self>) -> bool {
        let mut typed = self.entries.iter().map(|e| e.typed.read(cx).text().len());
        typed.all(|len| len > 0)
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let empty = self
            .entries
            .iter()
            .find(|e| e.typed.read(cx).text().len() == 0);
        match empty {
            Some(entry) => entry.typed.clone().update(cx, |s, cx| s.focus(window, cx)),
            None => self.save(self.environment.is_none(), cx),
        }
    }

    fn save(&mut self, once: bool, cx: &mut Context<Self>) {
        if self.saving || !self.is_filled(cx) {
            return;
        }
        self.saving = true;
        self.fault = None;
        let filled = self.entries.iter().map(|entry| Filled {
            name: entry.name.clone(),
            value: entry.typed.read(cx).value().to_string(),
            to: match (once, entry.secret) {
                (true, _) => Keep::Once,
                (false, true) => Keep::Secret,
                (false, false) => Keep::File,
            },
        });
        let filled = filled.collect();
        cx.emit(FillEvent::Keep(filled));
        cx.notify();
    }

    fn entry(&self, ix: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let entry = &self.entries[ix];
        let fill = cx.weak_entity();
        let secret = toggle(("plugin.fill.secret", ix), "Secret")
            .on(entry.secret)
            .on_change(move |on, window, cx| {
                fill.update(cx, |fill, cx| fill.hide(ix, on, window, cx))
                    .ok();
            });
        let place = (self.entries.len() == 1 && self.environment.is_some()).then(|| {
            tiny(match entry.secret {
                true => "Kept in Detached, out of git",
                false => "Saved in the environment's file",
            })
            .faint()
            .wraps()
        });
        let name = row()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(code(entry.name.clone()).strong()),
            )
            .child(tiny("Secret").faint())
            .child(secret);
        let id = SharedString::from(format!("plugin.fill.{}", entry.name));
        column()
            .child(name)
            .child(field(id, &entry.typed, entry.name.clone()))
            .children(place)
    }

    fn hide(&mut self, ix: usize, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.entries.get_mut(ix) {
            entry.secret = on;
            entry.typed.update(cx, |s, cx| s.set_masked(on, window, cx));
            cx.notify();
        }
    }

    fn acts(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let blank = (!self.is_filled(cx)).then_some("Fill them all first");
        let once = button("plugin.fill.once", "Only this time")
            .tip("Kept until Detached closes")
            .grey(blank)
            .on_click(cx.listener(|fill, _, _, cx| fill.save(true, cx)));
        let row = row();
        let Some(environment) = &self.environment else {
            return row.child(once.main().busy(self.saving));
        };
        let save = button("plugin.fill.save", format!("Save to {environment}"))
            .main()
            .shrinks(kit::tokens::width::tag())
            .busy(self.saving)
            .grey(blank)
            .on_click(cx.listener(|fill, _, _, cx| fill.save(false, cx)));
        row.child(save).child(once.quiet().disabled(self.saving))
    }

    fn made(&self, made: &Made, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let line = made.line;
        let run = button("plugin.fill.run", "Run it now")
            .main()
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(FillEvent::Run(line))));
        column()
            .child(code(made.name.clone()).strong())
            .children(made.value.clone().map(|value| code(value).wraps()))
            .child(small(made.by.clone()).dim().wraps())
            .child(row().child(run))
    }

    fn content(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let content = column().w(TIP).gap(space::MD);
        if let Some(made) = &self.made {
            return content.child(self.made(made, cx));
        }
        let many = self.entries.len();
        let title =
            (many > 1).then(|| heading(format!("Fill in {}", count(many, "value", "values"))));
        let picks = self.environment.is_none() && !self.environments.is_empty();
        let pick = picks.then(|| {
            let fill = cx.weak_entity();
            environments("plugin.fill.env", &self.environments, move |name, cx| {
                fill.update(cx, |_, cx| cx.emit(FillEvent::Pick(name))).ok();
            })
        });
        let entries: Vec<_> = (0..many).map(|ix| self.entry(ix, cx)).collect();
        let entries = column().gap(space::MD).children(entries);
        content
            .children(title)
            .children(pick.map(|pick| row().child(pick)))
            .child(
                column()
                    .max_h(height::menu())
                    .child(scroll("plugin.fill.values", entries)),
            )
            .children(self.fault.clone().map(|f| small(f).tone(Tone::Bad).wraps()))
            .child(self.acts(cx))
    }
}

impl Entry {
    fn new(read: &ReadResult, name: &str, window: &mut Window, cx: &mut Context<Fill>) -> Self {
        let of = find(read, name);
        let secret = match of.map(|v| v.state) {
            Some(VariableState::Secret) => true,
            Some(VariableState::Value) => false,
            _ => sounds_secret(name),
        };
        let text = of.and_then(|v| v.text.clone()).unwrap_or_default();
        let hint = if of.is_some_and(|v| v.state == VariableState::Secret) {
            "New value"
        } else {
            "Value"
        };
        let typed = cx.new(|cx| {
            FieldState::new(window, cx)
                .placeholder(hint)
                .default_value(text)
                .masked(secret)
        });
        let _typed = cx.subscribe_in(
            &typed,
            window,
            |fill, _, e: &FieldEvent, window, cx| match e {
                FieldEvent::PressEnter { .. } => fill.enter(window, cx),
                FieldEvent::Change => cx.notify(),
                _ => {}
            },
        );
        Self {
            name: name.to_owned(),
            typed,
            secret,
            _typed,
        }
    }
}

impl Render for Fill {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let first = self.entries.first().map(|e| e.typed.focus_handle(cx));
        let fill = cx.weak_entity();
        let close = move |cx: &mut gpui_kit::App| {
            fill.update(cx, |_, cx| cx.emit(FillEvent::Close)).ok();
        };
        let content = self.content(cx);
        float_by("plugin.fill", self.at, first, content, close, window, cx)
    }
}
