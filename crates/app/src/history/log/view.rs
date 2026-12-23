//! The log as it is drawn: its filters, the list and a commit's details.

use std::rc::Rc;

use detached_core::types::LogRefs;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Bounds, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Pixels, Render, Role, ScrollStrategy, StatefulInteractiveElement, Styled, Window, canvas, div,
    prelude::FluentBuilder, px,
};
use kernel::workspace::Workspace;
use kit::basis::{Icon, column, list, row, tiny};
use kit::controls::{button, field, icon_button, select, tip};
use kit::tokens::{space, width};
use kit::{Tone, colors};
use ui::Edge;

use super::Log;
use super::filters::{FIELDS, choices};
use crate::history::{Pick, message};
use crate::repos;
use crate::shell::popups::{QuickLookItem, open_quick_look};

const TRUNCATED: &str = "History truncated at 100,000 commits";

/// Commits Quick Look can step to on each side.
const AROUND: usize = 50;

/// Keeps the width of the place it fills in `slot`.
fn measure(slot: fn(&mut Log) -> &mut Pixels, cx: &Context<Log>) -> impl IntoElement + use<> {
    let this = cx.weak_entity();
    let measure = move |b: Bounds<Pixels>, _: &mut Window, cx: &mut App| {
        _ = this.update(cx, |log, cx| {
            if *slot(log) != b.size.width {
                *slot(log) = b.size.width;
                cx.notify();
            }
        });
    };
    canvas(measure, |_, _, _, _| {}).absolute().size_full()
}

impl Log {
    /// Whether the filters stand on one line and the details beside the list.
    fn wide(&self) -> bool {
        self.room >= width::letters(88)
    }

    fn bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let wide = self.wide();
        let first = row()
            .flex_1()
            .children(self.repo(window, cx))
            .child(div().min_w_0().child(self.revisions(cx)))
            .when(wide, |d| d.child(self.fields()))
            .child(div().flex_1())
            .child(self.status())
            .children(self.truncated.then(|| {
                div()
                    .id("log.truncated")
                    .test_support()
                    .min_w_0()
                    .tooltip(tip(TRUNCATED))
                    .child(tiny(TRUNCATED).tone(Tone::Waits))
            }))
            .child(
                icon_button("log.refresh", Icon::Refresh, "Refresh")
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            );
        column()
            .id("log.bar")
            .test_support()
            .flex_none()
            .px(space::MD)
            .py(space::SM)
            .child(first)
            .when(!wide, |d| d.child(self.fields()))
    }

    fn repo(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if self.own.is_some() {
            return None;
        }
        let this = cx.entity();
        let pick = move |next, window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                if this.repo_scope != next {
                    this.repo_scope = next;
                    this.timers = Default::default();
                    this.sync(window, cx);
                    cx.notify();
                }
            });
        };
        repos::repo_picker("log.repo", &self.repo_scope, false, pick, window, cx)
    }

    fn revisions(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let refs = &self.filters.refs;
        let lines = Some(refs).filter(|r| matches!(r, LogRefs::Lines { .. }));
        let (titles, all): (Vec<_>, Vec<_>) = choices(&self.names, lines).into_iter().unzip();
        let this = cx.weak_entity();
        select("log.refs", "Revisions", titles)
            .picked(all.iter().position(|r| r == refs))
            .on_pick(move |n, window, cx| {
                _ = this.update(cx, |this, cx| {
                    this.edit_filters(cx).refs = all[n].clone();
                    this.sync(window, cx);
                });
            })
    }

    fn fields(&self) -> impl IntoElement + use<> {
        let lines = self.filters.lines();
        let ranged = lines.is_some();
        let fields = self.inputs.iter().zip(FIELDS);
        let fields = fields.map(|(input, (id, name, letters))| {
            let mut place = div()
                .min_w_0()
                .flex_basis(px(0.))
                .when(self.wide(), |d| d.max_w(width::letters(letters)))
                .child(field(id, input, name).disabled(ranged));
            place.style().flex_grow = Some(letters as f32);
            place
        });
        row().flex_1().children(fields).children(lines.map(|lines| {
            div()
                .id("log.lineRange")
                .test_support()
                .aria_label(lines.clone())
                .flex_none()
                .child(tiny(lines).dim())
        }))
    }

    fn status(&self) -> impl IntoElement + use<> {
        let count = self.rows.len();
        let status = match (self.loading, count) {
            (true, _) => "Loading…".to_owned(),
            (_, 1) => "1 commit".to_owned(),
            _ => format!("{} commits", ui::fmt::thousands(count)),
        };
        div()
            .id("log.status")
            .test_support()
            .aria_label(status.clone())
            .flex_none()
            .child(tiny(status).faint())
    }

    /// What stands in place of the rows.
    fn instead(&self, cx: &Context<Self>) -> Option<AnyElement> {
        const ID: &str = "log.message";
        if let Some(e) = &self.error {
            return Some(message(ID, e.clone(), Tone::Bad).into_any_element());
        }
        if !self.rows.is_empty() {
            return None;
        }
        if self.loading {
            return Some(message("log.loading", "Loading…", Tone::Faint).into_any_element());
        }
        let words = self.filters.words();
        if words.is_empty() {
            let none = "No commits in this repository";
            return Some(message(ID, none, Tone::Dim).into_any_element());
        }
        let none = format!("No commits match · {}", words.join(" · "));
        let clear = button("log.clearFilters", "Clear filters")
            .on_click(cx.listener(|this, _, window, cx| this.clear_filters(window, cx)));
        let none = column()
            .track_focus(&self.focus)
            .flex_1()
            .items_center()
            .child(message(ID, none, Tone::Dim))
            .child(clear);
        Some(none.into_any_element())
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let rows = list("log.rows", self.rows.len(), move |ix, window, cx| {
            let row = this.update(cx, |this, cx| this.row(ix, window, cx));
            div().pr(space::SM).child(row)
        });
        column()
            .id("log.list")
            .test_support()
            .track_focus(&self.focus)
            .role(Role::ListBox)
            .relative()
            .flex_1()
            .min_h_0()
            .pl(space::SM)
            .child(measure(|log| &mut log.width, cx))
            .on_key_down(cx.listener(Self::key))
            .child(rows.track(&self.scroll))
            .into_any_element()
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &e.keystroke.modifiers;
        match e.keystroke.key.as_str() {
            _ if ui::menu::is_trigger(e) => self.keyboard_menu(window, cx),
            "space" if !keys.control && !keys.alt && !keys.platform => self.look(window, cx),
            "down" => self.step(true, cx),
            "up" => self.step(false, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Quick Look on the selected commit; the ones around it are a step away.
    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(repo), Some(last)) = (&self.filters.repo, self.rows.len().checked_sub(1)) else {
            return;
        };
        let picked = self.rows.iter().position(|r| self.sel.contains(&r.sha));
        let at = picked.unwrap_or(self.anchor.min(last));
        let repo_name = Workspace::get(cx).name_of(repo).to_string();
        let start = at.saturating_sub(AROUND);
        let around = &self.rows[start..(at + AROUND).min(self.rows.len())];
        let items = around.iter().map(|r| QuickLookItem::Commit {
            repo: repo.clone(),
            repo_name: repo_name.clone(),
            sha: r.sha.clone(),
            subject: r.subject.clone(),
        });
        let items = items.collect();
        let this = cx.weak_entity();
        let step = move |next: usize, _: &mut Window, cx: &mut App| {
            _ = this.update(cx, |log, cx| {
                let ix = start + next;
                if ix < log.rows.len() {
                    log.choose(ix, Pick::One, false, cx);
                    log.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
                }
            });
        };
        open_quick_look(items, at - start, Some(Rc::new(step)), window, cx);
    }

    /// The commit's details, beside the list or under it.
    fn side(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let (_, _, view) = self.details.as_ref()?;
        let line = colors(cx).line;
        let pane = match self.wide() {
            true => ui::pane("log.side", Edge::Left, 420., 260., 1000.).border_l_1(),
            false => ui::pane("log.under", Edge::Top, 360., 160., 1000.).border_t_1(),
        };
        let pane = pane.named("Commit details divider");
        Some(
            pane.flex()
                .flex_col()
                .border_color(line)
                .child(view.clone()),
        )
    }
}

impl Render for Log {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.filters.repo.is_none() {
            return message("log.message", "No repository", Tone::Dim).into_any_element();
        }
        self.jira.sync(&self.scope, cx);
        let bar = self.bar(window, cx);
        let branch = self.branch.as_ref().map(|b| self.branch_bar(b, cx));
        let body = self.instead(cx).unwrap_or_else(|| self.list(cx));
        let parts = div()
            .flex()
            .flex_1()
            .min_h_0()
            .when(!self.wide(), |d| d.flex_col())
            .child(body)
            .children(self.side(cx));
        column()
            .relative()
            .size_full()
            .gap_0()
            .child(measure(|log| &mut log.room, cx))
            .child(bar)
            .children(branch)
            .child(parts)
            .into_any_element()
    }
}
