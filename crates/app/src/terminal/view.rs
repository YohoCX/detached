//! A session's screen: its rows, the cursor and what lies over them, and the mouse.

use std::time::Instant;

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Bounds, Context, ElementInputHandler, Font, FontFallbacks, Hsla, InteractiveElement,
    IntoElement, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Point, Render, Rgba, Role, ScrollEvent, StatefulInteractiveElement,
    Styled, Window, accesskit, canvas, div, font, prelude::FluentBuilder, px, size,
};
use kernel::workspace::Workspace;
use kit::basis::{panel, row, small, tiny};
use kit::colors;
use kit::controls::{Button, button};
use kit::tokens::{height, space, width};

use super::cells::{Piece, row_labels, rows};
use super::ghostty::{self, Cursor, Gesture, Rgb};
use super::links;
use super::session::{Grid, Session};
use super::shapes::Fills;
use crate::{remote, util};

pub const CONTEXT: &str = "Terminal";
/// The characters of a folder's path that the bar shows.
const PATH_MOST: usize = 40;
const BUTTONS: [MouseButton; 3] = [MouseButton::Left, MouseButton::Middle, MouseButton::Right];

/// The path of a terminal's folder; a click copies it.
fn folder(path: String, cx: &App) -> Button {
    let copy = util::copy_path(&path);
    let repos = match Workspace::get(cx).session_repos() {
        [_] => &[],
        repos => repos,
    };
    let around = repos.iter().filter(|r| util::in_folder(&path, &r.path));
    let short = match around.max_by_key(|r| r.path.len()) {
        Some(repo) => named(&repo.name, &repo.path, &path),
        None => util::shorten_home(&path),
    };
    let short = util::elide_path(&short, PATH_MOST);
    button("terminal.cwd", short)
        .quiet()
        .shrinks(width::page())
        .tip(format!("Terminal in {path}. Copy folder path."))
        .on_click(move |_, window, cx| copy(window, cx))
}

/// `path` inside the checkout `root` of `repo`: the worktrees of a mission all end alike.
fn named(repo: &str, root: &str, path: &str) -> String {
    let (at, inside) = (util::folder_name(root), &path[root.len()..]);
    match at == repo {
        true => format!("{repo}{inside}"),
        false => format!("{repo} · {at}{inside}"),
    }
}

impl Render for Session {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.track_window(window, cx);
        super::font::ensure_nerd(cx);
        let mono = kit::theme(cx).mono.clone();
        // TUIs draw Nerd Font icons, which no text font has.
        let font = Font {
            fallbacks: Some(FontFallbacks::from_fonts(vec![
                "Symbols Nerd Font Mono".into(),
            ])),
            ..font(mono.clone())
        };
        let font_size = super::font::size(self.font_offset);
        // Whole device pixels, as the layout makes each row.
        let line = window.pixel_snap(px((f32::from(font_size) * 1.35).round()));
        let id = window.text_system().resolve_font(&font);
        let advance = window.text_system().advance(id, font_size, 'm');
        let cell = size(advance.map_or(font_size * 0.6, |a| a.width), line);
        let c = colors(cx);
        let a11y_active = window.is_a11y_active() || cx.is_test();
        let (rows, fills, cursor, accessible) = self.frame_data(window, cx, a11y_active);
        let caret = self.caret(cursor, cell, window, cx);
        let mut row_labels = row_labels(&rows, a11y_active).map(Vec::into_iter);
        if let Some(hovered) = &self.hovered_link
            && !self.links.contains(hovered)
        {
            self.hovered_link = None;
        }
        let link_overlays = links::render_overlays(
            &self.links,
            self.hovered_link.as_ref(),
            (self.away(), &self.cwd),
            cell,
            line,
            c.t1,
        );
        let hover_plate = self
            .hovered_link
            .as_ref()
            .map(|link| links::render_hover_plate(link, rows.len(), cx));
        let path = (!self.docked).then(|| {
            let path = folder(self.cwd.display().to_string(), cx);
            // The path's letters stand over the text of the screen.
            row().flex_none().ml(-space::WORDS).child(path)
        });
        let this = cx.entity();
        let input = this.clone();
        let focus = self.focus.clone();
        let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, cx: &mut App| {
            fills.paint(bounds.origin, cell, window);
            window.handle_input(&focus, ElementInputHandler::new(bounds, input), cx);
        };
        let measure = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            this.update(cx, |s, cx| {
                s.layout = Some((bounds, cell));
                s.ime.anchor = cursor.map(|c| Bounds::new(bounds.origin + c.at(cell), cell));
                let grid = Grid {
                    cols: (bounds.size.width / cell.width) as usize,
                    rows: (bounds.size.height / cell.height) as usize,
                };
                s.measure_resize(grid, cell, window, cx);
            })
        };
        div()
            .id("terminal")
            .test_support()
            .role(Role::Terminal)
            .aria_label("Terminal")
            .when_some(accessible, |view, (text, selection)| {
                attach_a11y(view, text, selection)
            })
            .track_focus(&self.focus)
            .key_context(CONTEXT)
            .flex()
            .flex_col()
            .size_full()
            .px(space::MD)
            .py(space::XS)
            .font_family(mono)
            .text_size(font_size)
            .line_height(line)
            .on_mouse_move(cx.listener(Self::mouse_move))
            .map(|d| {
                BUTTONS.into_iter().fold(d, |d, b| {
                    d.on_mouse_down(b, cx.listener(Self::mouse_down))
                        .on_mouse_up(b, cx.listener(Self::mouse_up))
                        .on_mouse_up_out(b, cx.listener(Self::mouse_up))
                })
            })
            .on_hover(cx.listener(Self::hover_changed))
            .on_key_up(cx.listener(Self::key_up))
            .on_scroll(cx.listener(Self::wheel))
            .children(path)
            .children(self.host_banner(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(canvas(measure, paint).absolute().size_full())
                    .children(rows.into_iter().enumerate().map(|(i, pieces)| {
                        let label = row_labels.as_mut().and_then(Iterator::next);
                        div()
                            .id(("terminal.row", i))
                            .test_support()
                            .when_some(label, |d, label| d.aria_label(label))
                            .relative()
                            .h(line)
                            .whitespace_nowrap()
                            .children(
                                pieces
                                    .into_iter()
                                    .filter_map(|p| p.drawn(cell.width, &font)),
                            )
                    }))
                    .children(link_overlays)
                    .child(caret)
                    .when_some(cursor.filter(|_| !self.ime.text.is_empty()), |view, at| {
                        view.child(
                            div()
                                .absolute()
                                .left(at.at(cell).x)
                                .top(at.at(cell).y)
                                .bg(c.bg.blend(c.pane))
                                .text_color(c.t1)
                                .underline()
                                .child(self.ime.text.clone()),
                        )
                    })
                    .children(hover_plate)
                    .children(self.paused_plate(cx))
                    .children(self.render_find_bar(cx)),
            )
    }
}

fn attach_a11y<E: StatefulInteractiveElement>(
    view: E,
    text: String,
    (sel_start, sel_end): (usize, usize),
) -> E {
    view.aria_value(text.clone())
        .a11y_synthetic_children(move |builder| {
            let mut run = accesskit::Node::new(Role::TextRun);
            run.set_character_lengths(text.chars().map(|c| c.len_utf8() as u8).collect::<Vec<_>>());
            run.set_value(text);
            let run_id = builder.synthetic_node_id(0);
            builder.push_child(run_id, run);
            builder
                .parent_node()
                .set_text_selection(accesskit::TextSelection {
                    anchor: accesskit::TextPosition {
                        node: run_id,
                        character_index: sel_start,
                    },
                    focus: accesskit::TextPosition {
                        node: run_id,
                        character_index: sel_end,
                    },
                });
        })
}

type A11yOutput = (String, (usize, usize));
type FrameData = (Vec<Vec<Piece>>, Fills, Option<Cursor>, Option<A11yOutput>);

impl Session {
    fn frame_data(&mut self, window: &Window, cx: &Context<Self>, a11y_active: bool) -> FrameData {
        let mut a11y_defer = None;
        let (rows, fills, cursor, find_status, accessible) = {
            let mut term = super::lock(&self.term);
            let (find_status, matches) = if self.find.is_some() {
                let status = term.search_refresh();
                let matches = term.viewport_matches();
                (Some(status), matches)
            } else {
                (None, Vec::new())
            };
            ghostty::Colors::get(cx).apply(&mut term);
            let focused = self.focus.is_focused(window);
            let (rows, fills, cursor) = rows(&mut term, focused, &matches, colors(cx));
            let cols = u16::try_from(term.grid().cols).unwrap_or(u16::MAX);
            self.links = links::collect(&rows, term.viewport_link_meta(), cols);
            let accessible = a11y_active.then(|| {
                let force = cx.is_test() && !window.is_a11y_active();
                let (snap, defer) = self.a11y.snapshot(&term, Instant::now(), force);
                a11y_defer = defer;
                (snap.text.text().to_owned(), snap.selected_char_range())
            });
            (rows, fills, cursor, find_status, accessible)
        };
        match a11y_defer {
            Some(delay) if self.a11y_trailing.is_none() => {
                self.a11y_trailing = Some(kernel::spawn_entity(cx, async move |this, cx| {
                    cx.background_executor().timer(delay).await;
                    let _ = this.update(cx, |s, cx| {
                        s.a11y_trailing = None;
                        cx.notify();
                    });
                }));
            }
            Some(_) => {}
            None => self.a11y_trailing = None,
        }
        if let Some(status) = find_status {
            self.sync_find_count(status);
        }
        (rows, fills, cursor, accessible)
    }

    fn host_banner(&self, cx: &Context<Self>) -> Option<gpui_kit::AnyElement> {
        let mut parts = Vec::new();
        if let Some((pty, link)) = self.host_link(cx) {
            parts.push(format!("{pty} · {link}"));
        } else if self.viewing_host() {
            parts.push("Another window or computer types here".into());
        }
        if self.older_omitted() {
            parts.push("Older output is not shown".into());
        }
        if parts.is_empty() {
            return None;
        }
        let label = parts.join(" · ");
        Some(
            div()
                .flex()
                .flex_none()
                .min_w_0()
                .items_center()
                .gap(space::MD)
                .h(height::control())
                .mb(space::XS)
                .overflow_hidden()
                .child(
                    div()
                        .id("terminal.link")
                        .test_support()
                        .aria_label(label.clone())
                        .flex_1()
                        .min_w_0()
                        .child(tiny(label).dim()),
                )
                .when(self.viewing_host(), |row| {
                    row.child(
                        button("terminal.take-control", "Take terminal control")
                            .quiet()
                            .on_click(cx.listener(|s, _, _, cx| s.take_control(cx))),
                    )
                })
                .into_any_element(),
        )
    }

    /// Over the screen while its shell does not answer.
    fn paused_plate(&self, cx: &App) -> Option<gpui_kit::AnyElement> {
        let status = match (self.host_status()?, self.ended) {
            (status, true) => status.to_owned(),
            (status, false) if self.holds_input() => {
                format!("{status} What you type waits for it.")
            }
            (status, false) => format!("{status} Terminal input is paused."),
        };
        let plate = panel(cx)
            .id("terminal.host-status")
            .test_support()
            .aria_label(status.clone())
            .flex()
            .flex_col()
            .items_center()
            .gap(space::MD)
            .px(space::LG)
            .py(space::MD)
            .child(small(status))
            .children(self.ended.then(super::new_terminal));
        let center = div().flex().items_center().justify_center();
        Some(center.absolute().inset_0().child(plate).into_any_element())
    }

    fn host_link(&self, cx: &App) -> Option<(String, String)> {
        let scope = self.away()?;
        let name = remote::machine_name(&scope.id().machine, cx);
        let link = remote::host_for(scope.id(), cx).map(|host| host.link_line());
        Some((format!("On {name}"), link.unwrap_or("Not connected".into())))
    }

    /// The viewport row and column of the cell under `pos`.
    fn cell_at(&self, pos: Point<Pixels>) -> Option<(usize, usize)> {
        let (b, cell) = self.layout?;
        let x = f32::from(pos.x - b.origin.x).max(0.);
        let y = f32::from(pos.y - b.origin.y).max(0.);
        let col = ((x / f32::from(cell.width)) as usize).min(self.grid.cols.saturating_sub(1));
        let row = ((y / f32::from(cell.height)) as usize).min(self.grid.rows.saturating_sub(1));
        Some((row, col))
    }

    fn select(&mut self, g: Gesture, pos: Point<Pixels>) {
        let (Some((b, cell)), Some(at)) = (self.layout, self.cell_at(pos)) else {
            return;
        };
        let xy = (f32::from(pos.x - b.origin.x), f32::from(pos.y - b.origin.y));
        let size = (f32::from(cell.width), f32::from(cell.height));
        super::lock(&self.term).select(g, at, xy, size);
        self.a11y.selection_changed();
    }

    /// Mouse reports go to apps that asked for them, unless Shift is held to select.
    fn reports(&self, m: &Modifiers) -> bool {
        !self.viewing_host() && self.host_status().is_none() && self.mode().mouse && !m.shift
    }

    fn report(
        &mut self,
        button: u8,
        at: (usize, usize),
        pressed: bool,
        m: &Modifiers,
        cx: &mut Context<Self>,
    ) {
        let b = button + 4 * m.shift as u8 + 8 * m.alt as u8 + 16 * m.control as u8;
        let (row, col) = at;
        let bytes = if self.mode().sgr_mouse {
            let end = if pressed { 'M' } else { 'm' };
            format!("\x1b[<{b};{};{}{end}", col + 1, row + 1).into_bytes()
        } else if col < 223 && row < 223 {
            let b = if pressed { b } else { 3 + (b & !3) };
            vec![0x1b, b'[', b'M', 32 + b, 33 + col as u8, 33 + row as u8]
        } else {
            return;
        };
        self.write(bytes, cx);
    }

    /// The link covering `pos` when `pos` lies inside the viewport and input is not paused.
    pub(super) fn link_at(&self, pos: Point<Pixels>) -> Option<links::TerminalLink> {
        let (b, cell) = self.layout?;
        if !b.contains(&pos) || self.host_status().is_some() {
            return None;
        }
        let col = (f32::from(pos.x - b.origin.x) / f32::from(cell.width)) as usize;
        let row = (f32::from(pos.y - b.origin.y) / f32::from(cell.height)) as usize;
        links::at_cell(&self.links, row, col).cloned()
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_click = None;
        self.focus_click_at = None;
        self.pressed_link = None;
        self.reported = None;
        if e.button == MouseButton::Right && !self.reports(&e.modifiers) {
            window.focus(&self.focus, cx);
            return self.show_menu(e.position, window, cx);
        }
        if e.button == MouseButton::Left
            && is_mod_click(&e.modifiers, cx)
            && let Some(link) = self.link_at(e.position)
        {
            window.focus(&self.focus, cx);
            self.pressed_link = Some(link);
            return;
        }
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
            self.focus_click = Some(e.button);
            if e.button == MouseButton::Left && !self.reports(&e.modifiers) {
                self.focus_click_at = Some(e.position);
            }
            return;
        }
        let Some(at) = self.cell_at(e.position) else {
            return;
        };
        if self.reports(&e.modifiers) {
            self.reported = Some(e.button);
            return self.report(number_of(e.button), at, true, &e.modifiers, cx);
        }
        if e.button != MouseButton::Left {
            return;
        }
        self.select(Gesture::Press, e.position);
        self.pressed = true;
        cx.notify();
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.pressed_button.is_none() {
            let hovered = self.link_at(e.position);
            if self.hovered_link != hovered {
                self.hovered_link = hovered;
                cx.notify();
            }
            return;
        }
        if self.pressed_link.is_some() {
            return;
        }
        if self.focus_click == e.pressed_button {
            let Some(start) = self.focus_click_at.filter(|&at| at != e.position) else {
                return;
            };
            self.focus_click = None;
            self.focus_click_at = None;
            self.select(Gesture::Press, start);
            self.pressed = true;
        }
        let (Some(pressed), Some(at)) = (e.pressed_button, self.cell_at(e.position)) else {
            return;
        };
        if self.reported == Some(pressed) {
            if self.mode().mouse_drag && self.reports(&Modifiers::none()) {
                self.report(32 + number_of(pressed), at, true, &e.modifiers, cx);
            }
        } else if self.pressed && pressed == MouseButton::Left {
            self.select(Gesture::Drag, e.position);
            cx.notify();
        }
    }

    fn mouse_up(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.focus_click == Some(e.button) {
            self.focus_click = None;
            self.focus_click_at = None;
            return;
        }
        if e.button == MouseButton::Left
            && let Some(link) = self.pressed_link.take()
        {
            if self.link_at(e.position).as_ref() == Some(&link) {
                links::open(&link, self.away(), &self.cwd, cx);
            }
            return;
        }
        if e.button == MouseButton::Left && std::mem::take(&mut self.pressed) {
            self.select(Gesture::Release, e.position);
        }
        if self.reported == Some(e.button) {
            self.reported = None;
            if let Some(at) = self.cell_at(e.position)
                && self.reports(&Modifiers::none())
            {
                self.report(number_of(e.button), at, false, &e.modifiers, cx);
            }
        }
    }

    fn hover_changed(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if !*hovered && self.hovered_link.take().is_some() {
            cx.notify();
        }
    }

    fn wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((_, cell)) = self.layout else {
            return;
        };
        self.scrolled += f32::from(e.delta.pixel_delta(cell.height).y) / f32::from(cell.height);
        let lines = self.scrolled.trunc() as i32;
        if lines == 0 {
            return;
        }
        self.scrolled -= lines as f32;
        let mode = self.mode();
        if self.reports(&e.modifiers) {
            if let Some(at) = self.cell_at(e.position) {
                let b = if lines > 0 { 64 } else { 65 };
                for _ in 0..lines.abs() {
                    self.report(b, at, true, &e.modifiers, cx);
                }
            }
        } else if !self.viewing_host()
            && self.host_status().is_none()
            && mode.alt_screen
            && mode.alt_scroll
        {
            let key = match (lines > 0, mode.app_cursor) {
                (true, true) => "\x1bOA",
                (true, false) => "\x1b[A",
                (false, true) => "\x1bOB",
                (false, false) => "\x1b[B",
            };
            self.write(key.repeat(lines.unsigned_abs() as usize).into_bytes(), cx);
        } else {
            self.hovered_link = None;
            super::lock(&self.term).scroll(lines as isize);
            cx.notify();
        }
    }
}

fn is_mod_click(m: &Modifiers, cx: &App) -> bool {
    m.secondary(cx) && !m.alt && !m.shift && !m.function && (m.control ^ m.platform)
}

/// A button's number in mouse reports.
fn number_of(b: MouseButton) -> u8 {
    match b {
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        _ => 0,
    }
}

pub(super) fn rgb_of(c: Hsla) -> Rgb {
    let Rgba { r, g, b, .. } = c.to_rgb();
    let u = |v: f32| (v * 255.).round() as u8;
    Rgb {
        r: u(r),
        g: u(g),
        b: u(b),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_folder_begins_with_its_repository() {
        let named = |root: &str, path: &str| super::named("api", root, path);
        assert_eq!(named("/trees/api/retry", "/trees/api/retry"), "api · retry");
        assert_eq!(
            named("/trees/api/retry", "/trees/api/retry/src"),
            "api · retry/src"
        );
        assert_eq!(named("/dev/api", "/dev/api/src"), "api/src");
    }
}
