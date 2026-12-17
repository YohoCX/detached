//! Mission peek: centered sheet over Overview (↑/↓ switches cards, ↵ opens room, Accept/Rework).

use std::collections::HashSet;

use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder, relative,
};

use crate::sessions;
use crate::shell::data::{self, MissionCard, MissionPeekData};
use crate::shell::rails::section_label;
use ui::key_hints::HintClick;
use ui::overlay::{Kind, Layer, size};
use ui::theme::{control, mono, room, segment};
use ui::{self, Icon, radius, space, text, theme};

pub(crate) const ID: &str = "popup.missionPeek";

pub(crate) struct MissionPeek {
    session_id: String,
    expanded_repos: HashSet<String>,
    _shell: Option<Subscription>,
}

impl MissionPeek {
    fn new(session_id: String, window: &Window, cx: &mut Context<Self>) -> Self {
        let _shell =
            crate::shell::shell(window, cx).map(|shell| cx.observe(&shell, |_, _, cx| cx.notify()));
        Self {
            session_id,
            expanded_repos: HashSet::new(),
            _shell,
        }
    }

    fn all_cards(cx: &App) -> Vec<MissionCard> {
        let (mut ready, working) = data::mission_cards(cx);
        ready.extend(working);
        ready
    }

    fn current_index(&self, cards: &[MissionCard]) -> Option<usize> {
        cards
            .iter()
            .position(|c| c.session_id == self.session_id)
            .or_else(|| (!cards.is_empty()).then_some(0))
    }

    fn snapshot(&self, window: &Window, cx: &App) -> Option<(usize, usize, MissionPeekData)> {
        crate::shell::mission_peek_snapshot(&self.session_id, window, cx)
    }

    fn step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let cards = Self::all_cards(cx);
        if cards.is_empty() {
            return;
        }
        let cur = self.current_index(&cards).unwrap_or(0) as isize;
        let len = cards.len() as isize;
        let next = ((cur + delta) % len + len) as usize % cards.len();
        self.session_id = cards[next].session_id.clone();
        self.expanded_repos.clear();
        crate::shell::set_focused_card(Some(self.session_id.clone()), window, cx);
        cx.notify();
    }

    fn open_room(&self, window: &mut Window, cx: &mut App) {
        let Some((_, _, peek)) = self.snapshot(window, cx) else {
            return;
        };
        crate::shell::close_overlay(window, cx);
        sessions::open_room(&peek.card.session_id, window, cx);
    }

    fn rework(&self, window: &mut Window, cx: &mut App) {
        let Some((_, _, peek)) = self.snapshot(window, cx) else {
            return;
        };
        crate::shell::close_overlay(window, cx);
        data::rework_mission(&peek.card.session_id, window, cx);
    }

    fn accept(&self, window: &mut Window, cx: &mut App) {
        let Some((_, _, peek)) = self.snapshot(window, cx) else {
            return;
        };
        let sid = peek.card.session_id.clone();
        if peek.has_asks {
            super::open_ask_sheet_for_session(&sid, window, cx);
        } else {
            crate::shell::close_overlay(window, cx);
            crate::shell::show_review(Some(sid), window, cx);
        }
    }

    fn handle_key(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = &e.keystroke.modifiers;
        if m.control && !m.alt && !m.platform && !m.shift {
            return match e.keystroke.key.as_str() {
                "p" => {
                    self.step(-1, window, cx);
                    true
                }
                "n" => {
                    self.step(1, window, cx);
                    true
                }
                _ => false,
            };
        }
        if m.control || m.alt || m.platform {
            return false;
        }
        match e.keystroke.key.as_str() {
            "up" | "k" => {
                self.step(-1, window, cx);
                true
            }
            "down" | "j" => {
                self.step(1, window, cx);
                true
            }
            "enter" => {
                self.open_room(window, cx);
                true
            }
            "a" => {
                self.accept(window, cx);
                true
            }
            "c" => {
                self.rework(window, cx);
                true
            }
            _ => false,
        }
    }

    fn render_header(&self, me: Entity<Self>, window: &Window, cx: &App) -> AnyElement {
        let t = theme(cx);
        let Some((idx, total, peek)) = self.snapshot(window, cx) else {
            return div()
                .text_size(text::title())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child("Mission peek")
                .into_any_element();
        };
        let pos = format!("{} / {total}", idx + 1);
        let prev_me = me.clone();
        let next_me = me;
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(space::XXS)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::MD)
                            .min_w_0()
                            .child(ui::signal_dot(peek.card.signal, cx))
                            .child(
                                div()
                                    .id("mission.peek.title")
                                    .test_support()
                                    .aria_label(peek.card.title.clone())
                                    .min_w_0()
                                    .truncate()
                                    .text_size(text::heading())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(peek.card.title.clone()),
                            )
                            .child(ui::signal_pill(
                                "mission.peek.signal",
                                peek.card.pill_signal,
                                peek.card.pill_label.clone(),
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(peek.meta),
                    ),
            )
            .when(total > 1, |h| {
                h.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::XS)
                        .child(
                            div()
                                .id("mission.peek.pos")
                                .test_support()
                                .aria_label(pos.clone())
                                .font_family(mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(pos),
                        )
                        .child(
                            ui::quiet_button("mission.peek.prev", "↑", cx)
                                .test_support()
                                .role(Role::Button)
                                .aria_label("Previous mission")
                                .h(segment::height())
                                .on_hint_click(move |_, w, cx| {
                                    prev_me.update(cx, |v, cx| v.step(-1, w, cx));
                                }),
                        )
                        .child(
                            ui::quiet_button("mission.peek.next", "↓", cx)
                                .test_support()
                                .role(Role::Button)
                                .aria_label("Next mission")
                                .h(segment::height())
                                .on_hint_click(move |_, w, cx| {
                                    next_me.update(cx, |v, cx| v.step(1, w, cx));
                                }),
                        ),
                )
            })
            .into_any_element()
    }
}

impl Render for MissionPeek {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let Some((_, _, peek)) = self.snapshot(window, cx) else {
            return ui::placeholder("No missions available.", cx).into_any_element();
        };

        let summary_card = ui::card(div(), cx)
            .flex()
            .flex_col()
            .gap(space::SM)
            .px(space::LG)
            .py(space::MD)
            .child(section_label("Session summary", cx))
            .child(
                div()
                    .text_size(text::body())
                    .text_color(t.fg)
                    .child(peek.summary),
            )
            .child(
                ui::card_inset(div(), cx)
                    .id("mission.peek.gate")
                    .test_support()
                    .aria_label(peek.gate.clone())
                    .px(space::MD)
                    .py(space::SM)
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .text_color(t.fg)
                    .child(peek.gate),
            )
            .child(
                div()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(format!("Council: {}", peek.council)),
            );

        let turns_section = (!peek.turns.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap(space::SM)
                .child(section_label("Recent turns", cx))
                .children(peek.turns.iter().enumerate().map(|(i, turn)| {
                    ui::card(div(), cx)
                        .id(("mission.peek.turn", i))
                        .test_support()
                        .aria_label(turn.stat.clone())
                        .flex()
                        .flex_col()
                        .gap(space::XS)
                        .px(space::LG)
                        .py(space::MD)
                        .child(
                            div()
                                .flex()
                                .min_w_0()
                                .items_center()
                                .justify_between()
                                .gap(space::MD)
                                .child(
                                    div()
                                        .id(("mission.peek.turn.who", i))
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(text::small())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.fg)
                                        .tooltip({
                                            let tip = turn.who.clone();
                                            move |w, cx| Tooltip::new(tip.clone()).build(w, cx)
                                        })
                                        .child(turn.who.clone()),
                                )
                                .child(
                                    div()
                                        .id(("mission.peek.turn.stat", i))
                                        .min_w_0()
                                        .max_w(relative(0.5))
                                        .truncate()
                                        .font_family(mono(cx))
                                        .text_size(text::label())
                                        .text_color(t.muted)
                                        .tooltip({
                                            let tip = turn.stat.clone();
                                            move |w, cx| Tooltip::new(tip.clone()).build(w, cx)
                                        })
                                        .child(turn.stat.clone()),
                                ),
                        )
                        .child(
                            div()
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child(turn.text.clone()),
                        )
                }))
        });

        let repos_section = (!peek.repos.is_empty()).then(|| {
            const COL_WEIGHTS: [f32; 3] = [1.2, 1.0, 1.8];
            div()
                .flex()
                .flex_col()
                .gap(space::SM)
                .child(section_label("Changes per repo", cx))
                .child(
                    ui::card(div(), cx)
                        .flex()
                        .flex_col()
                        .px(space::LG)
                        .py(space::XS)
                        .child(
                            div()
                                .flex()
                                .gap(space::MD)
                                .py(space::XS)
                                .text_size(text::label())
                                .text_color(t.muted)
                                .children(
                                    ["Repository", "Branch", "Status"]
                                        .into_iter()
                                        .zip(COL_WEIGHTS)
                                        .map(|(h, w)| {
                                            div()
                                                .flex_1()
                                                .flex_grow(w)
                                                .min_w_0()
                                                .truncate()
                                                .child(h)
                                        }),
                                ),
                        )
                        .children(peek.repos.iter().enumerate().map(|(i, r)| {
                            let has_files = !r.files.is_empty();
                            let expanded = has_files && self.expanded_repos.contains(&r.name);
                            let files_line = has_files.then(|| {
                                let shown: Vec<&str> =
                                    r.files.iter().take(6).map(String::as_str).collect();
                                let extra = r.files.len().saturating_sub(shown.len());
                                let mut text = shown.join(" · ");
                                if extra > 0 {
                                    text.push_str(&format!(" · +{extra} more"));
                                }
                                text
                            });
                            let mut tip = format!("{} ({})\n{}", r.name, r.branch, r.status);
                            if let Some(files) = &files_line {
                                tip.push_str(&format!("\nFiles: {files}"));
                            }
                            let repo_key = r.name.clone();
                            let row = div()
                                .id(("mission.peek.repo", i))
                                .test_support()
                                .aria_label(format!("{} · {} · {}", r.name, r.branch, r.status))
                                .aria_description(tip.clone())
                                .flex()
                                .items_center()
                                .gap(space::MD)
                                .h(room::row())
                                .border_t_1()
                                .border_color(t.line)
                                .when(has_files, |d| {
                                    d.role(Role::Button)
                                        .tab_index(0)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(t.hover))
                                        .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
                                        .on_hint_click(cx.listener(move |this, _, _, cx| {
                                            if !this.expanded_repos.remove(&repo_key) {
                                                this.expanded_repos.insert(repo_key.clone());
                                            }
                                            cx.notify();
                                        }))
                                })
                                .tooltip(move |w, cx| {
                                    let tip = SharedString::from(tip.clone());
                                    Tooltip::element(move |_, _| tip.clone().test_text(tip.clone()))
                                        .build(w, cx)
                                })
                                .child(
                                    div()
                                        .flex()
                                        .flex_1()
                                        .flex_grow(COL_WEIGHTS[0])
                                        .min_w_0()
                                        .items_center()
                                        .gap(space::XS)
                                        .when(has_files, |d| {
                                            d.child(
                                                div().flex_none().text_color(t.muted).child(
                                                    if expanded {
                                                        Icon::Down
                                                    } else {
                                                        Icon::Chevron
                                                    }
                                                    .size(control::CHEVRON),
                                                ),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id(("mission.peek.repo.name", i))
                                                .min_w_0()
                                                .truncate()
                                                .font_family(mono(cx))
                                                .text_size(text::small())
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.fg)
                                                .child(r.name.clone()),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(("mission.peek.repo.branch", i))
                                        .flex_1()
                                        .flex_grow(COL_WEIGHTS[1])
                                        .min_w_0()
                                        .truncate()
                                        .font_family(mono(cx))
                                        .text_size(text::label())
                                        .text_color(t.muted)
                                        .child(r.branch.clone()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .flex_grow(COL_WEIGHTS[2])
                                        .min_w_0()
                                        .truncate()
                                        .text_size(text::small())
                                        .text_color(t.muted)
                                        .child(r.status.clone()),
                                );
                            div().flex().flex_col().child(row).when(expanded, |d| {
                                d.when_some(files_line, |d, line| {
                                    d.child(
                                        div()
                                            .id(("mission.peek.repo.files", i))
                                            .test_support()
                                            .aria_label(line.clone())
                                            .pl(space::XL)
                                            .pb(space::SM)
                                            .font_family(mono(cx))
                                            .text_size(text::label())
                                            .text_color(t.muted)
                                            .child(line),
                                    )
                                })
                            })
                        })),
                )
        });

        let body = div()
            .id("mission.peek.scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(space::XL)
            .gap(space::LG)
            .child(summary_card)
            .children(turns_section)
            .children(repos_section);

        let footer = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .px(space::XL)
            .py(space::MD)
            .border_t_1()
            .border_color(t.line)
            .bg(t.card)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(space::MD)
                    .whitespace_nowrap()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(hint("↑↓", "switch", cx))
                    .child(hint("Space", "toggle", cx))
                    .child(hint("Esc", "close", cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        ui::quiet_button("mission.peek.openRoom", "Open room", cx)
                            .test_support()
                            .h(segment::height())
                            .gap(space::XS)
                            .on_hint_click(cx.listener(|this, _, w, cx| this.open_room(w, cx)))
                            .child(ui::kbd("↵", cx)),
                    )
                    .child(
                        ui::button("mission.peek.rework", "Rework", cx)
                            .test_support()
                            .h(segment::height())
                            .gap(space::XS)
                            .on_hint_click(cx.listener(|this, _, w, cx| this.rework(w, cx)))
                            .child(ui::kbd("C", cx)),
                    )
                    .child(
                        ui::primary_button(
                            "mission.peek.accept",
                            SharedString::from(peek.primary_label.clone()),
                            cx,
                        )
                        .test_support()
                        .role(Role::Button)
                        .aria_label(peek.primary_label)
                        .h(segment::height())
                        .px(space::LG)
                        .gap(space::XS)
                        .on_hint_click(cx.listener(|this, _, w, cx| this.accept(w, cx)))
                        .child(kbd_on_primary("A", cx)),
                    ),
            );

        div()
            .id("mission.peek")
            .test_support()
            .aria_label(peek.card.title)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(body)
            .child(footer)
            .into_any_element()
    }
}

pub(crate) fn open(session_id: String, window: &mut Window, cx: &mut App) {
    crate::shell::set_focused_card(Some(session_id.clone()), window, cx);
    let view = cx.new(|cx| MissionPeek::new(session_id, window, cx));
    let header_view = view.clone();
    let body_view = view.clone();
    let key_view = view.clone();
    let layer = Layer::new(
        ID,
        "Mission peek",
        Kind::sheet(size::SHEET_WIDE),
        move |_, _| body_view.clone().into_any_element(),
    )
    .fixed()
    .trigger_key("space")
    .watch(&view)
    .header(move |w, cx| {
        header_view
            .read(cx)
            .render_header(header_view.clone(), w, cx)
    })
    .on_key(move |e, w, cx| key_view.update(cx, |v, cx| v.handle_key(e, w, cx)));
    crate::shell::open_overlay(layer, window, cx);
}

fn hint(key: &'static str, label: &'static str, cx: &App) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::XS)
        .child(ui::kbd(key, cx))
        .child(label)
        .into_any_element()
}

pub(super) fn kbd_on_primary(chord: impl Into<SharedString>, cx: &App) -> AnyElement {
    let t = theme(cx);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .px(space::XS)
        .rounded(radius::KBD)
        .border_1()
        .border_color(t.primary_fg.opacity(0.28))
        .bg(t.primary_fg.opacity(0.16))
        .font_family(mono(cx))
        .text_size(text::label())
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.primary_fg)
        .child(chord.into())
        .into_any_element()
}
