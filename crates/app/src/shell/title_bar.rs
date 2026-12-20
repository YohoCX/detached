//! The shell's title bar (full and chat-only) and session breadcrumb.

use std::collections::HashSet;

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::TitleBar;
use gpui_kit::{
    App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use kernel::activity::{Activity, Level};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use super::{Shell, ShellView, right_rail_allowed, toggle_chat_only};
use crate::actions;
use crate::{chat, dock, keymap, sessions};
use ui::key_hints::HintClick;
use ui::theme::{mono, rail, segment};
use ui::{self, Icon, Signal, radius, space, text, theme};

const MAC: bool = cfg!(target_os = "macos");

impl Shell {
    pub(super) fn title_bar(
        &self,
        waiting_count: usize,
        [files_open, right_open]: [bool; 2],
        live_turns: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);

        let needs = if waiting_count == 0 {
            ui::titled_action(
                ui::icon_button("title.needs", Icon::Bell.size(rail::ICON), cx)
                    .h(segment::height())
                    .min_w(segment::height()),
                "Needs you",
                "waiting.show",
            )
            .test_support()
            .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "waiting.show"))
        } else {
            let jump_chord = keymap::chord_for_in("waiting.show", window, cx);
            ui::titled_action(
                ui::pressable("title.needs")
                    .h(segment::height())
                    .px(space::MD)
                    .gap(space::SM)
                    .rounded(radius::ITEM)
                    .text_size(text::small())
                    .font_weight(FontWeight::MEDIUM)
                    .whitespace_nowrap()
                    .text_color(t.fg)
                    .hover(|s| s.bg(t.hover).text_color(t.fg))
                    .child("Needs you")
                    .child(ui::signal_dot(Signal::Wait, cx))
                    .child(
                        ui::metric(waiting_count.to_string(), px(0.), cx)
                            .text_size(text::label())
                            .text_color(t.fg),
                    )
                    .when(!jump_chord.is_empty(), |b| b.child(ui::kbd(jump_chord, cx))),
                format!("Needs you · {waiting_count}"),
                "waiting.show",
            )
            .test_support()
            .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "waiting.show"))
        };

        if self.view == ShellView::ChatOnly {
            let workspace = Workspace::get(cx);
            let title = self.chat_only.as_ref().map_or_else(
                || workspace.session_name().into(),
                |((repo, n), _)| {
                    let tab = chat::tab_title(repo, *n, cx);
                    if workspace.session_tab_only() {
                        tab
                    } else {
                        format!("{} / {tab}", workspace.session_name()).into()
                    }
                },
            );
            let files_chord = keymap::chord_for_in("panel.project", window, cx);
            let view = self.chat_only.as_ref().map(|(_, v)| v.clone());
            let (heading, can_continue) = view
                .as_ref()
                .map(|v| v.read(cx).heading(cx))
                .unwrap_or_default();
            let terminal = (can_continue).then(|| {
                ui::button("title.continueInTerminal", "Continue in terminal", cx)
                    .test_support()
                    .h(segment::height())
                    .on_hint_click(move |_, w, cx| {
                        if let Some(v) = &view {
                            chat::ChatView::continue_in_terminal(v, w, cx);
                        }
                    })
            });
            let (back_id, back_label) = if workspace.session_tab_only() {
                ("title.chatTab", "← Chat tab")
            } else {
                ("title.sessionRoom", "← Session room")
            };
            let back = ui::quiet_button(back_id, back_label, cx)
                .test_support()
                .aria_label(back_label)
                .h(segment::height())
                .on_hint_click(|_, w, cx| toggle_chat_only(w, cx));
            let files_btn = ui::pressable("title.files")
                .test_support()
                .role(Role::Button)
                .aria_label("Files")
                .aria_toggled(files_open.into())
                .h(segment::height())
                .px(space::MD)
                .gap(space::SM)
                .rounded(radius::ITEM)
                .text_size(text::small())
                .font_weight(FontWeight::MEDIUM)
                .text_color(if files_open { t.fg } else { t.muted })
                .when(files_open, |b| {
                    b.bg(t.active_bg).shadow(vec![ui::marker(cx)])
                })
                .when(!files_open, |b| b.hover(|s| s.bg(t.hover).text_color(t.fg)))
                .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "panel.project"))
                .child("Files")
                .when(!files_chord.is_empty(), |b| {
                    b.child(ui::kbd(files_chord, cx))
                });
            // TitleBar's inner wrapper lacks min_w_0; inset_0 keeps the row from expanding the bar.
            return TitleBar::new()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .h(rail::titlebar())
                .pl_0()
                .bg(t.window_bg)
                .border_b_1()
                .border_color(t.line)
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_hidden()
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .overflow_hidden()
                                .items_center()
                                .gap(space::SM)
                                .px(space::LG)
                                .when(MAC, |b| b.pl(rail::TITLEBAR_MAC_PL))
                                .child(
                                    div()
                                        .flex()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .items_center()
                                        .gap(space::SM)
                                        .child(back)
                                        .child(div().flex_none().text_color(t.muted).child("·"))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(text::small())
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.fg)
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .id("title.chat")
                                                .test_support()
                                                .aria_label(SharedString::from(heading.clone()))
                                                .min_w_0()
                                                .truncate()
                                                .font_family(mono(cx))
                                                .text_size(text::label())
                                                .text_color(t.muted)
                                                .child(heading),
                                        )
                                        .when(crate::remote::active_host(cx).is_some(), |d| {
                                            d.children(self.workspaces.iter().cloned())
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .gap(space::SM)
                                        .children(terminal)
                                        .child(files_btn)
                                        .child(needs),
                                ),
                        ),
                );
        }

        let chat_only_btn = (self.view == ShellView::Session).then(|| {
            ui::titled_action(
                ui::quiet_button("title.chatOnly", "Chat only", cx).h(segment::height()),
                "Chat only",
                "session.chatOnly",
            )
            .test_support()
            .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "session.chatOnly"))
        });

        let right_rail_btn = right_rail_allowed(self.view, cx).then(|| {
            let a = Activity::global(cx).read(cx);
            let unread = a.unread;
            let unread_errors =
                unread > 0 && a.log.iter().any(|e| e.unread && e.level == Level::Error);
            let tip = if right_open {
                "Hide right rail"
            } else {
                "Show right rail"
            };
            let mut aria = String::from(tip);
            if live_turns > 0 {
                aria += &format!(" · {live_turns} live");
            }
            if unread > 0 {
                aria += &format!(" · {unread} unread");
            }
            let dot = if unread_errors {
                Some(Signal::Fail)
            } else if unread > 0 {
                Some(Signal::Wait)
            } else if live_turns > 0 {
                Some(Signal::Pulse)
            } else {
                None
            };
            ui::titled_action(
                ui::icon_button("title.rightRail", Icon::PanelRight.size(rail::ICON), cx),
                aria,
                "panel.rightRail",
            )
            .test_support()
            .relative()
            .aria_toggled(right_open.into())
            .when(right_open, |b| {
                b.bg(t.active_bg)
                    .text_color(t.fg)
                    .shadow(vec![ui::marker(cx)])
            })
            .when_some(dot, |b, signal| {
                b.child(
                    div()
                        .absolute()
                        .top(space::XS)
                        .right(space::XS)
                        .child(ui::signal_dot(signal, cx)),
                )
            })
            .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "panel.rightRail"))
            .child(ui::anchor("title.rightRail"))
        });

        let crumb = (self.view == ShellView::Session).then(|| breadcrumb(cx));
        let new_chord = keymap::chord_for_in("mission.new", window, cx);
        let new_mission = ui::primary_button("title.newMission", "New mission", cx)
            .test_support()
            .role(Role::Button)
            .aria_label("New mission")
            .h(segment::height())
            .px(space::LG)
            .gap(space::SM)
            .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "mission.new"))
            .when(!new_chord.is_empty(), |b| {
                b.child(kbd_primary(new_chord, cx))
            })
            .child(ui::anchor("title.newMission"));

        // TitleBar's inner wrapper lacks min_w_0; inset_0 keeps the row from expanding the bar.
        TitleBar::new()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .h(rail::titlebar())
            .pl_0()
            .bg(t.window_bg)
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .overflow_hidden()
                            .items_center()
                            .gap(space::SM)
                            .px(space::LG)
                            .when(MAC, |b| b.pl(rail::TITLEBAR_MAC_PL))
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .items_center()
                                    .gap(space::SM)
                                    .children(self.workspaces.iter().cloned())
                                    .children(self.branches.iter().cloned())
                                    .children(crumb),
                            )
                            .when(!self.center.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .gap(space::SM)
                                        .children(self.center.iter().cloned()),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(space::SM)
                                    .children(chat_only_btn)
                                    .child(needs)
                                    .children(self.right.iter().cloned())
                                    .children(right_rail_btn)
                                    .child(new_mission),
                            ),
                    ),
            )
    }
}

fn breadcrumb(cx: &App) -> impl IntoElement + use<> {
    let t = theme(cx);
    let w = Workspace::get(cx);
    let (name, detail, tip) = if let Some((name, _)) = sessions::provision::new_page(cx) {
        (name, String::new(), None)
    } else {
        let tab = w
            .shown()
            .filter(|doc| **doc != Doc::SessionOverview)
            .and_then(|_| {
                let (tabs, active) = dock::focused_tabs(cx);
                tabs.into_iter().nth(active).map(|(_, title)| title)
            });
        if w.session_tab_only() {
            (
                tab.unwrap_or_else(|| w.session_name().into()),
                "No repos attached".into(),
                None,
            )
        } else {
            let set = w.sessions().iter().find(|s| s.id == w.session_id());
            let n = w.session_repos().len();
            let gone = n == 0 && set.is_some_and(detached_core::sessions::Workset::worktrees_gone);
            let detail = if gone {
                "Worktree removed".into()
            } else {
                format!("{n} {}", if n == 1 { "repo" } else { "repos" })
            };
            let base = (!gone).then(|| {
                let bases: HashSet<&str> = set
                    .iter()
                    .flat_map(|s| &s.members)
                    .map(|m| m.base_sha.as_str())
                    .collect();
                match bases.into_iter().collect::<Vec<_>>()[..] {
                    [base] => Some(ui::fmt::short_sha(base, 7).to_owned()),
                    _ => None,
                }
            });
            let base = base.flatten();
            let name = w.session_name().to_owned();
            let tip = (tab.is_some() || base.is_some()).then(|| {
                let mut parts = vec![match &tab {
                    Some(tab) => format!("{name} / {tab}"),
                    None => name.clone(),
                }];
                parts.push(detail.clone());
                if let Some(sha) = base {
                    parts.push(format!("base {sha}"));
                }
                SharedString::from(parts.join(" · "))
            });
            (name, detail, tip)
        }
    };
    let label = if detail.is_empty() {
        name.clone()
    } else {
        format!("{name} {detail}")
    };
    div()
        .id("title.session")
        .test_support()
        .aria_label(SharedString::from(label))
        .when_some(tip, |d, tip| d.tooltip(ui::tooltip::for_text(tip)))
        .flex()
        .min_w_0()
        .items_center()
        .gap(space::SM)
        .text_size(text::small())
        .child(div().text_color(t.muted).child("/"))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child(name),
        )
        .when(!detail.is_empty(), |d| {
            d.child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(detail),
            )
        })
}

fn kbd_primary(chord: impl Into<SharedString>, cx: &App) -> gpui_kit::Div {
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
}
