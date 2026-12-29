//! What a form asks for: values of variables, runs, and the pane at its side.

use std::rc::Rc;

use detached_core::plugins::files::{ReadResult, VariableState};
use gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Pixels,
    Point, SharedString, Styled, Window, canvas, div, px, relative, size,
};
use kit::basis::{Icon, column};
use kit::controls::{Button, icon_button};
use kit::fmt::count;
use kit::frame::split;
use kit::input::RopeExt;
use kit::patterns::{tab, tabs};
use kit::tokens::{self, height, space};

use super::PluginFile;
use crate::files::code::EditLine;
use crate::files::form::{
    Fill, FillEvent, Filled, FormEvent, is_known, missing_for, named, variables,
};
use crate::files::result::MarkId;

/// The pane beside a file: the variables of its form, and what ran last.
#[derive(Default)]
pub(super) struct Side {
    /// As it was asked; else a form has it where there is room.
    pub open: Option<bool>,
    pub shows_result: bool,
}

/// The place of a control pressed at `at`, for what opens under it.
pub(super) fn under(at: Point<Pixels>) -> Bounds<Pixels> {
    Bounds::centered_at(at, size(px(0.), height::control()))
}

impl PluginFile {
    pub(super) fn asked(&mut self, event: &FormEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            FormEvent::Send(line, at) => self.run_line(*line, under(*at), window, cx),
            FormEvent::Stop => self.cancel_run(cx),
            FormEvent::Show(line) => {
                let mark = MarkId::at(&self.marks(), *line);
                self.pane.update(cx, |p, cx| p.pick(mark, cx));
                self.side = Side {
                    open: Some(true),
                    shows_result: true,
                };
                cx.notify();
            }
            FormEvent::Pick(name) => self.pick_env(Some(name.clone()), cx),
            FormEvent::Ask(name, by) => {
                let read = self.read.clone();
                self.ask(&read, std::slice::from_ref(name), (*by, None), window, cx);
            }
        }
    }

    /// Runs the mark on a line, once what it lacks is filled in.
    pub(super) fn run_line(
        &mut self,
        line: u32,
        by: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.fresh {
            let mark = MarkId::at(&self.marks(), line);
            return self.run(mark, Some((by, window.window_handle())), cx);
        }
        let lacks = missing_for(&self.read, line);
        match lacks.is_empty() {
            true => self.run_known(line, cx),
            false => {
                let mark = MarkId::at(&self.marks(), line);
                self.ask(&self.read.clone(), &lacks, (by, mark), window, cx);
            }
        }
    }

    pub(super) fn ask(
        &mut self,
        read: &ReadResult,
        names: &[String],
        place: (Bounds<Pixels>, Option<MarkId>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fill = cx.new(|cx| Fill::new(read, names, place, window, cx));
        let events = cx.subscribe(&fill, |this, _, event, cx| match event {
            FillEvent::Close => {
                this.fill = None;
                cx.notify();
            }
            FillEvent::Pick(name) => this.pick_env(Some(name.clone()), cx),
            FillEvent::Keep(values) => this.keep(values.clone(), cx),
            FillEvent::Run(line) => {
                this.fill = None;
                this.run_known(*line, cx);
            }
            FillEvent::EditLine(line) => {
                this.fill = None;
                cx.emit(EditLine(*line));
                cx.notify();
            }
        });
        self.fill = Some((fill, events));
        self.show_environments(cx);
        cx.notify();
    }

    fn keep(&mut self, values: Vec<Filled>, cx: &mut Context<Self>) {
        let Some(file) = self.file.clone() else {
            return;
        };
        let environment = self.selected_env.clone();
        let asked = self.fill.as_ref().map(|(fill, _)| fill.entity_id());
        let is_own = move |(fill, _): &mut (Entity<Fill>, _)| Some(fill.entity_id()) == asked;
        kernel::spawn_entity(cx, async move |this, cx| {
            for Filled { name, value, to } in values {
                let environment = environment.clone();
                let kept = cx.update(|cx| {
                    (file.scope).plugin_file_keep(
                        cx,
                        file.opened(cx),
                        environment,
                        (name, value),
                        to,
                    )
                });
                if let Err(error) = kept.await {
                    return crate::tell(&this, cx, error.to_string(), |this, why, cx| {
                        let Some(own) = this.fill.as_mut() else {
                            return false;
                        };
                        let shown = is_own(own);
                        if shown {
                            own.0.update(cx, |fill, cx| fill.fail(why.to_owned(), cx));
                        }
                        shown
                    });
                }
            }
            let _ = this.update(cx, |this, cx| {
                if let Some((fill, _)) = this.fill.take_if(is_own) {
                    this.then = fill.read(cx).then().map(|mark| (mark, environment));
                }
                this.refresh_envs(cx);
                this.read(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn show_read(&mut self, read: Rc<ReadResult>, cx: &mut Context<Self>) {
        self.read = read.clone();
        let is_first = self.form(cx).is_none();
        self.form
            .update(cx, |form, cx| form.set_read(read.clone(), cx));
        if is_first {
            let caret = self.editor.read(cx).cursor_position().line + 1;
            self.show_line(caret, cx);
        }
        self.show_last(cx);
        if read.late {
            return;
        }
        if let Some((fill, _)) = &self.fill
            && !fill.update(cx, |fill, cx| fill.still_lacks(&read, cx))
        {
            self.then = fill
                .read(cx)
                .then()
                .map(|mark| (mark, self.selected_env.clone()));
            self.fill = None;
        }
        if let Some((mark, env)) = self.then.take()
            && env == self.selected_env
            && let Some(line) = mark.line(&self.marks())
        {
            self.run_known(line, cx);
        }
    }

    /// Goes to the card of a line, when there are cards.
    pub(in crate::files) fn show_line(&mut self, line: u32, cx: &mut Context<Self>) {
        self.form.update(cx, |form, cx| form.show_line(line, cx));
    }

    pub(super) fn show_last(&mut self, cx: &mut Context<Self>) {
        let last = self.pane.read(cx).last(&self.marks(), cx);
        self.form.update(cx, |form, cx| form.set_last(last, cx));
    }

    pub(super) fn show_environments(&mut self, cx: &mut Context<Self>) {
        let all = match self.wants_env {
            true => self.environments.clone().unwrap_or_default(),
            false => Vec::new(),
        };
        let picked = self.selected_env.clone();
        if let Some((fill, _)) = &self.fill {
            let (picked, all) = (picked.clone(), all.clone());
            fill.update(cx, |fill, cx| fill.set_environments(picked, all, cx));
        }
        self.form
            .update(cx, |form, cx| form.set_environments(picked, all, cx));
    }

    /// The card at `line` is busy, now with the one named `first` when that runs before it.
    pub(super) fn runs(
        &mut self,
        (line, first): (u32, Option<SharedString>),
        cx: &mut Context<Self>,
    ) {
        self.form.update(cx, |form, cx| form.run(line, first, cx));
    }

    /// Opens the variable under a press on the text, when its caret is in one.
    pub(in crate::files) fn press(
        &mut self,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = self.editor.read(cx);
        let (text, caret) = (editor.text(), editor.selected_range().start);
        let row = editor.cursor_position().line as usize;
        let start = text.line_start_offset(row);
        let line = text.slice(start..text.line_end_offset(row)).to_string();
        let found = named(&line).find_map(|(range, name)| {
            let range = start + range.start..start + range.end;
            let by = editor.range_to_bounds(&range)?;
            let here = caret >= range.start && caret <= range.end && by.contains(&at);
            here.then(|| (name.to_owned(), by))
        });
        if let Some((name, by)) = found.filter(|(name, _)| is_known(&self.read, name)) {
            let read = self.read.clone();
            self.ask(&read, &[name], (by, None), window, cx);
        }
    }

    pub(super) fn overlay(&self) -> Option<Entity<Fill>> {
        self.fill.as_ref().map(|(fill, _)| fill.clone())
    }

    fn is_side_open(&self, cx: &App) -> bool {
        self.side.open.unwrap_or_else(|| {
            let has_room = self
                .width
                .is_some_and(|w| w >= tokens::files::form_beside());
            match self.form(cx) {
                Some(form) => has_room && (self.side.shows_result || form.read(cx).has_variables()),
                None => self.side.shows_result,
            }
        })
    }

    pub(super) fn side_button(plugin: &Entity<Self>, cx: &App) -> Option<Button> {
        let p = plugin.read(cx);
        p.form(cx)?;
        let (open, plugin) = (p.is_side_open(cx), plugin.clone());
        let side = icon_button("plugin.side", Icon::PanelRight, "Variables and result");
        Some(side.toggles(open).on_click(move |_, _, cx| {
            plugin.update(cx, |p, cx| {
                p.side.open = Some(!open);
                cx.notify();
            });
        }))
    }

    fn side(plugin: &Entity<Self>, cx: &App) -> Option<AnyElement> {
        let p = plugin.read(cx);
        if !p.is_side_open(cx) {
            return None;
        }
        if !p.form.read(cx).has_variables() {
            return Some(p.pane.clone().into_any_element());
        }
        let missing = p.read.variables.iter();
        let missing = missing
            .filter(|v| v.state == VariableState::Missing)
            .count();
        let waits =
            (missing > 0).then(|| format!("{} to fill in", count(missing, "value", "values")));
        let plugin = plugin.clone();
        let strip = tabs(
            "plugin.side.tabs",
            [
                tab("plugin.side.variables", "Variables").waits(waits),
                tab("plugin.side.result", "Result"),
            ],
        )
        .picked(usize::from(p.side.shows_result))
        .on_pick(move |ix, _, cx| {
            plugin.update(cx, |p, cx| {
                p.side.shows_result = ix == 1;
                cx.notify();
            });
        });
        let body = match p.side.shows_result {
            true => p.pane.clone().into_any_element(),
            false => variables(&p.form, cx).into_any_element(),
        };
        let side = column()
            .size_full()
            .min_h_0()
            .gap(space::XS)
            .p(space::XS)
            .child(strip)
            .child(div().flex().flex_col().flex_1().min_h_0().child(body));
        Some(side.into_any_element())
    }

    /// `view` with the pane beside it, or under it where there is little room.
    pub(in crate::files) fn beside(
        plugin: &Entity<Self>,
        view: AnyElement,
        cx: &App,
    ) -> AnyElement {
        let p = plugin.read(cx);
        let side = Self::side(plugin, cx);
        if side.is_none() && p.form(cx).is_none() && p.fill.is_none() {
            return view;
        }
        let resized = plugin.clone();
        let resize = move |size: Option<f32>, _: &mut Window, cx: &mut App| {
            resized.update(cx, |p, cx| p.set_split_size(size, cx));
        };
        let closed = side.is_none();
        let side = side.unwrap_or_else(|| div().into_any_element());
        let first = tokens::files::code_least().into();
        let size = p.split_size.map_or(first, relative);
        let layout = split("plugin.split", size, view, side, resize).closed(closed);
        let narrow = p.width.is_some_and(|w| w < tokens::width::page());
        let layout = if narrow { layout.below() } else { layout };
        let measured = plugin.clone();
        let measure = canvas(
            |bounds, _, _| bounds.size.width,
            move |_, width, _, cx| {
                let plugin = measured.clone();
                cx.defer(move |cx| plugin.update(cx, |p, cx| p.set_width(width, cx)));
            },
        );
        div()
            .relative()
            .size_full()
            .min_h_0()
            .child(measure.absolute().inset_0())
            .child(layout)
            .children(p.overlay())
            .into_any_element()
    }
}
