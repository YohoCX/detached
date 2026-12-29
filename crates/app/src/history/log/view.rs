//! The log as it is drawn: its filters, the list and a commit's details.

use std::rc::Rc;

use detached_core::git::error_summary;
use detached_core::types::LogRefs;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Bounds, Context, Entity, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Pixels, Render, Role, StatefulInteractiveElement, Styled, Window, canvas, div,
    prelude::FluentBuilder, px,
};
use kernel::workspace::Workspace;
use kit::basis::{Icon, column, list, row, tiny};
use kit::controls::{button, field, icon_button, line_menu, menu, tip};
use kit::frame::split;
use kit::tokens::{space, width};
use kit::{Tone, colors};

use super::Log;
use super::filters::FIELDS;
use crate::files::DiffView;
use crate::history::{Pick, message};
use crate::repos::{self, Chosen, all_names, branch_button, branch_pick};
use crate::shell::popups::{QuickLookItem, open_quick_look};
use crate::sizes;

const TRUNCATED: &str = "History truncated at 100,000 commits";

const ALL: &str = "All branches";
const HEAD: &str = "HEAD";

/// Commits Quick Look can step to on each side.
const AROUND: usize = 50;

/// Keeps the bounds of the place it fills; redraws when `keep` says layout depends on it.
fn measure(
    keep: fn(&mut Log, Bounds<Pixels>) -> bool,
    cx: &Context<Log>,
) -> impl IntoElement + use<> {
    let this = cx.weak_entity();
    let measure = move |b: Bounds<Pixels>, _: &mut Window, cx: &mut App| {
        _ = this.update(cx, |log, cx| {
            if keep(log, b) {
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

    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let wide = self.wide();
        let first = row()
            .flex_1()
            .children(self.repo(cx))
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

    fn repo(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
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
        repos::repo_menu("log.repo", &self.repo_scope, false, pick, cx)
    }

    fn revisions(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let label = match &self.filters.refs {
            LogRefs::All => ALL,
            LogRefs::Head => HEAD,
            LogRefs::Branch { name } => name,
            LogRefs::Lines { .. } => "Selected lines",
        };
        branch_button("log.refs", label)
            .on_click(cx.listener(|this, _, window, cx| this.choose_revisions(window, cx)))
    }

    fn choose_revisions(&self, window: &mut Window, cx: &mut Context<Self>) {
        let here = match &self.filters.refs {
            LogRefs::All => Some(Chosen::Own(0)),
            LogRefs::Head => Some(Chosen::Own(1)),
            LogRefs::Branch { name } => Some(Chosen::Branch(name.clone())),
            LogRefs::Lines { .. } => None,
        };
        let this = cx.weak_entity();
        let on_pick = move |to: Chosen, window: &mut Window, cx: &mut App| {
            let refs = match to {
                Chosen::Own(0) => LogRefs::All,
                Chosen::Own(_) => LogRefs::Head,
                to => LogRefs::Branch { name: to.name() },
            };
            _ = this.update(cx, |this, cx| {
                this.edit_filters(cx).refs = refs;
                this.sync(window, cx);
            });
        };
        branch_pick(
            "Log of",
            &self.scope,
            self.filters.repo.as_deref(),
            all_names,
        )
        .own([ALL, HEAD])
        .here(here)
        .open(on_pick, window, cx);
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
            _ if self.error.is_some() => String::new(),
            _ => kit::fmt::count(count, "commit", "commits"),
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
            return Some(message(ID, error_summary(e), Tone::Bad).into_any_element());
        }
        if !self.rows.is_empty() {
            return None;
        }
        if self.loading {
            return Some(message("log.loading", "Loading…", Tone::Faint).into_any_element());
        }
        if self.filters.are_empty() {
            let none = "No commits yet.";
            return Some(message(ID, none, Tone::Dim).into_any_element());
        }
        let clear = button("log.clearFilters", "Clear filters")
            .on_click(cx.listener(|this, _, window, cx| this.clear_filters(window, cx)));
        let none = column()
            .track_focus(&self.focus)
            .flex_1()
            .items_center()
            .child(message(ID, "No commits match.", Tone::Dim))
            .child(clear);
        Some(none.into_any_element())
    }

    fn list(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let lit = self.lit();
        let rows = list("log.rows", self.rows.len(), move |ix, window, cx| {
            let row = this.update(cx, |this, cx| this.row(ix, lit == Some(ix), window, cx));
            div().pr(space::SM).child(row)
        });
        let this = cx.weak_entity();
        let make = move |cx: &mut App| {
            this.update(cx, |this, cx| this.keyboard_menu(cx))
                .unwrap_or_else(|_| menu())
        };
        let list = column()
            .id("log.list")
            .test_support()
            .track_focus(&self.focus)
            .role(Role::ListBox)
            .relative()
            .flex_1()
            .min_h_0()
            .pl(space::SM)
            .child(measure(
                |log, b| {
                    log.height = b.size.height;
                    let changed = log.width != b.size.width;
                    log.width = b.size.width;
                    changed
                },
                cx,
            ))
            .on_key_down(cx.listener(Self::key))
            .child(rows.track(&self.scroll));
        line_menu("log.menu", list, self.spot.clone(), make, window, cx).into_any_element()
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &e.keystroke.modifiers;
        if keys.control || keys.alt || keys.platform {
            return;
        }
        match e.keystroke.key.as_str() {
            "space" if !keys.shift => self.look(window, cx),
            "down" => self.move_by(1, keys.shift, cx),
            "up" => self.move_by(-1, keys.shift, cx),
            "pagedown" => self.move_by(self.page() as isize, keys.shift, cx),
            "pageup" => self.move_by(-(self.page() as isize), keys.shift, cx),
            "home" => self.move_to(0, keys.shift, cx),
            "end" => self.move_to(usize::MAX, keys.shift, cx),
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
        let at = picked.unwrap_or(self.anchor().min(last));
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
                }
            });
        };
        open_quick_look(items, at - start, Some(Rc::new(step)), window, cx);
    }

    /// A file of the picked commit in the list's place.
    fn file(&self, diff: Entity<DiffView>, cx: &App) -> AnyElement {
        div()
            .id("log.file")
            .test_support()
            .size_full()
            .p(space::SM)
            .when(self.wide(), |d| {
                d.border_r_1().border_color(colors(cx).line)
            })
            .child(diff)
            .into_any_element()
    }

    /// The list, and a picked commit's details beside it or under it.
    fn parts(&self, list: AnyElement, cx: &App) -> impl IntoElement + use<> {
        let list = div().flex().size_full().min_h_0().child(list);
        let details = self.details.as_ref().map(|(_, _, view)| view.clone());
        let wide = self.wide();
        let (id, key, first) = match (wide, self.diff.is_some()) {
            (true, _) => ("log.side", "size.log.side", 420.),
            (_, false) => ("log.under", "size.log.under", 360.),
            (_, true) => ("log.under", "size.log.under.file", 220.),
        };
        let size = sizes::size(key, px(first), cx);
        let side = div().size_full().children(details.clone());
        split(id, size, list, side, sizes::keep(key))
            .closed(details.is_none())
            .map(|s| if wide { s } else { s.below() })
    }
}

impl Render for Log {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.filters.repo.is_none() {
            return message("log.message", "No repository", Tone::Dim).into_any_element();
        }
        self.jira.sync(&self.scope, cx);
        let bar = self.bar(cx);
        let body = match self.diff.clone() {
            Some(diff) => self.file(diff, cx),
            None => (self.instead(cx)).unwrap_or_else(|| self.list(window, cx)),
        };
        let parts = div().flex_1().min_h_0().child(self.parts(body, cx));
        column()
            .relative()
            .size_full()
            .gap_0()
            .child(measure(
                |log, b| {
                    let changed = log.room != b.size.width;
                    log.room = b.size.width;
                    changed
                },
                cx,
            ))
            .when(self.diff.is_some(), |d| {
                d.on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_diff(window, cx);
                    }
                }))
            })
            .child(bar)
            .child(parts)
            .into_any_element()
    }
}
