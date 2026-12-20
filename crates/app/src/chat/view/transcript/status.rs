use std::path::Path;

use detached_core::backend::{Model, Past, Piece, TurnConfig, effort_label};
use detached_core::run_record::TurnRecord;
use gpui_kit::base::{ObservedElement, TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Div, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Role, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px, relative,
};
use kernel::calls::ChatAction;
use kernel::session::{Item, State};
use ui::key_hints::HintClick;
use ui::theme::{chat as size, control};
use ui::{self, Icon, radius, space, text, theme};

use super::super::format::{kind, model_label, seconds, tool_summary_in, turn_labels};
use super::super::{At, ChatView};
use super::{RowCtx, ToolState};
use crate::util::{age, now};

/// Past conversations an empty chat offers.
const PAST: usize = 5;

impl ChatView {
    /// "Context cleared" over the last `/clear`, folding what came before it.
    pub(super) fn divider(&self, cut: usize, cx: &App) -> AnyElement {
        let open = self.earlier == Some(cut);
        let t = theme(cx);
        let me = self.me.clone();
        let action = if open { "Hide earlier" } else { "Show earlier" };
        let rule = || div().flex_1().h(px(1.)).bg(t.line);
        ui::pressable("chat.earlier")
            .test_support()
            .role(Role::Button)
            .aria_label(action)
            .flex()
            .items_center()
            .gap(space::MD)
            .when(open, |d| d.pt(space::XXL))
            .text_size(text::label())
            .text_color(t.muted)
            .cursor_pointer()
            .hover(|s| s.text_color(t.fg))
            .on_hint_click(move |_, _, cx| {
                _ = me.update(cx, |v, cx| {
                    v.earlier = (!open).then_some(cut);
                    v.transcript = None;
                    cx.notify();
                })
            })
            .child(rule())
            .child(format!("Context cleared · {action}"))
            .child(rule())
            .into_any_element()
    }

    /// Interleaved tools and thoughts: collapsed once done, open while running or failed.
    pub(super) fn group(
        &self,
        entries: &[(usize, (At, &Item))],
        ctx: &RowCtx,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let Some(&(first, _)) = entries.first() else {
            return div().into_any_element();
        };
        let Some(key) = entries.iter().find_map(|(_, (_, item))| match item {
            Item::Tool(tool) => Some(tool.id.clone()),
            _ => None,
        }) else {
            return div().into_any_element();
        };
        let t = theme(cx);
        let mut status = ToolState::Done;
        let mut counts: Vec<(String, usize)> = vec![];
        let mut actions = 0usize;
        let mut thoughts = 0usize;
        for &(_, (at, item)) in entries {
            match item {
                Item::Tool(tool) => {
                    actions += 1;
                    status = status.max(self.tool_state(at, tool, cx));
                    let name = kind(tool);
                    match counts.iter_mut().find(|(n, _)| *n == name) {
                        Some((_, c)) => *c += 1,
                        None => counts.push((name, 1)),
                    }
                }
                Item::Thought(_) => thoughts += 1,
                _ => {}
            }
        }
        let open = self.toggled.contains(&key) != (status >= ToolState::Failed);
        let names = counts
            .iter()
            .map(|(n, c)| match c {
                1 => n.to_string(),
                c => format!("{n} ×{c}"),
            })
            .collect::<Vec<_>>()
            .join(", ");
        let action_word = if actions == 1 { "action" } else { "actions" };
        let summary = match thoughts {
            0 => format!("{actions} {action_word} · {names}"),
            1 => format!("{actions} {action_word} · {names} · 1 thought"),
            n => format!("{actions} {action_word} · {names} · {n} thoughts"),
        };
        let header = ui::pressable(("chat.group", first))
            .test_support()
            .role(Role::Button)
            .aria_label(SharedString::from(summary.clone()))
            .aria_description(status.label())
            .min_w_0()
            .overflow_hidden()
            .h(size::status())
            .gap(space::SM)
            .px(space::MD)
            .rounded(radius::WIDGET)
            .text_size(text::small())
            .text_color(t.muted)
            .cursor_pointer()
            .hover(|s| s.bg(t.hover).text_color(t.fg))
            .on_hint_click({
                let me = self.me.clone();
                move |_, _, cx| {
                    me.update(cx, |this, cx| {
                        if !this.toggled.remove(&key) {
                            this.toggled.insert(key.clone());
                        }
                        cx.notify();
                    })
                    .ok();
                }
            })
            .child(status.icon(cx))
            .child(div().flex_1().min_w_0().truncate().child(summary))
            .child(ui::icon_slot(
                if open { Icon::Down } else { Icon::Chevron }.size(control::SMALL_ICON),
            ));
        let lines = open.then(|| {
            let children: Vec<_> = entries
                .iter()
                .map(|&(i, (at, item))| self.item(i, (at, item), true, ctx, window, cx))
                .collect();
            div()
                .flex()
                .flex_col()
                .gap(space::XXS)
                .ml(space::MD)
                .pl(space::SM)
                .border_l_1()
                .border_color(t.line)
                .children(children)
        });
        div()
            .flex()
            .flex_col()
            .gap(space::XS)
            .child(header)
            .children(lines)
            .into_any_element()
    }

    pub(in crate::chat::view) fn row(
        &self,
        i: usize,
        label: impl Into<SharedString>,
    ) -> ObservedElement<Stateful<Div>> {
        div()
            .id(("chat.item", i))
            .test_support()
            .aria_label(label)
            .w_full()
            .min_w_0()
    }

    pub(in crate::chat::view) fn user_bubble(
        &self,
        i: usize,
        label: String,
        cx: &App,
    ) -> ObservedElement<Stateful<Div>> {
        let t = theme(cx);
        self.row(i, label)
            .w_auto()
            .max_w(relative(0.85))
            .px(space::LG)
            .py(space::MD)
            .rounded(radius::FIELD)
            .bg(t.user_bg)
            .text_color(t.fg)
            .text_size(theme::doc::body())
            .line_height(relative(theme::doc::LINE_HEIGHT))
    }

    pub(super) fn user(&self, i: usize, text: String, cx: &App) -> AnyElement {
        div()
            .flex()
            .justify_end()
            .child(self.user_bubble(i, format!("You: {text}"), cx).child(text))
            .into_any_element()
    }

    /// Compact turn footer with full metadata in its tooltip and a hover copy button.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn end(
        &self,
        i: usize,
        at: At,
        ok: bool,
        ms: Option<u64>,
        config: &TurnConfig,
        record: Option<&TurnRecord>,
        cx: &App,
    ) -> AnyElement {
        let t = theme(cx);
        let chat = self.session.read(cx);
        let s = chat.sessions[at.0].read(cx);
        let items = &s.items[..at.1];
        let from = items
            .iter()
            .rposition(|it| matches!(it, Item::User(_)))
            .map_or(0, |u| u + 1);
        let answer = items[from..]
            .iter()
            .filter_map(|it| match it {
                Item::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let cur = chat.current().map(|s| s.read(cx));
        let opened = cur.filter(|s| s.version.is_some());
        let active_models = match cur.map(|s| &s.models[..]) {
            Some(m) if !m.is_empty() => m,
            _ => &s.models[..],
        };
        let labels = |c: &TurnConfig, m: &[Model]| {
            turn_labels(c, if m.is_empty() { active_models } else { m })
        };
        let (turn_model, turn_effort) = labels(config, &s.models);
        let prev = items
            .iter()
            .rev()
            .find_map(|it| match it {
                Item::End { config, .. } | Item::PastTurn(config) => {
                    Some(labels(config, &s.models))
                }
                _ => None,
            })
            .or_else(|| {
                chat.sessions[..at.0].iter().rev().find_map(|prev_s| {
                    let prev_s = prev_s.read(cx);
                    prev_s.items.iter().rev().find_map(|it| match it {
                        Item::End { config, .. } | Item::PastTurn(config) => {
                            Some(labels(config, &prev_s.models))
                        }
                        _ => None,
                    })
                })
            });
        let active_model = opened
            .map_or(chat.model.as_deref(), |s| s.option("model"))
            .filter(|m| *m != "default")
            .map(|m| model_label(m, active_models));
        let active_effort = opened
            .map_or(chat.effort.as_deref(), |s| {
                s.option("effort").filter(|e| !e.is_empty())
            })
            .map(effort_label);
        let show =
            |turn: &Option<String>, prev: Option<&Option<String>>, active: &Option<String>| {
                turn.is_some()
                    && match prev {
                        Some(prev) => turn != prev,
                        None => active.is_some() && turn != active,
                    }
            };
        let mut full = vec![];
        let mut compact = vec![];
        if let Some(model) = &turn_model {
            full.push(model.clone());
            if show(&turn_model, prev.as_ref().map(|(m, _)| m), &active_model) {
                compact.push(model.clone());
            }
        }
        if let Some(effort) = &turn_effort {
            full.push(effort.clone());
            if show(&turn_effort, prev.as_ref().map(|(_, e)| e), &active_effort) {
                compact.push(effort.clone());
            }
        }
        if let Some(ms) = ms {
            let dur = seconds(ms);
            full.push(match ok {
                true => format!("Done in {dur}"),
                false => format!("Stopped after {dur}"),
            });
            if !ok {
                compact.push("Stopped".into());
            }
            compact.push(dur);
        }
        if let Some(total) = record
            .filter(|r| r.metrics.tokens.is_some())
            .map(|r| r.metrics.total_tokens())
            .filter(|&n| n > 0)
        {
            let count = ui::fmt::tokens(total);
            full.push(format!("{count} tokens"));
            compact.push(count);
        }
        let tip = SharedString::from(full.join(" · "));
        let label = if compact.is_empty() {
            tip.clone()
        } else {
            SharedString::from(compact.join(" · "))
        };
        let copy = (!answer.is_empty()).then(|| {
            ui::titled(
                ui::icon_button(("chat.copy", i), Icon::Copy.size(control::SMALL_ICON), cx)
                    .h(size::status())
                    .min_w(size::status()),
                "Copy the answer",
            )
            .test_support()
            .invisible()
            .group_hover(ui::HOVER, |s| s.visible())
            .on_hint_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(answer.clone()))
            })
        });
        let label_tip = tip.clone();
        div()
            .id(("chat.item", i))
            .test_support()
            .aria_label(tip.clone())
            .group(ui::HOVER)
            .flex()
            .min_w_0()
            .max_w_full()
            .min_h(size::status())
            .items_center()
            .gap(space::XS)
            .text_size(text::small())
            .text_color(t.muted)
            .child(
                div()
                    .id(("chat.end.label", i))
                    .test_support()
                    .aria_label(label.clone())
                    .aria_description(tip)
                    .min_w_0()
                    .truncate()
                    .tooltip(move |window, cx| Tooltip::new(label_tip.clone()).build(window, cx))
                    .child(label),
            )
            .children(copy)
            .into_any_element()
    }

    /// Shortcuts and recent conversations above the composer in an empty chat.
    pub(in crate::chat::view) fn empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let s = self.session.read(cx);
        let enabled = kernel::chat::provider_config_in(s.scope(), cx).shows(s.provider);
        if !enabled && s.current().is_none() {
            let provider = s.provider;
            let scope = crate::chat::route(s.scope(), cx).filter(|scope| scope.is_connected());
            return div()
                .id("chat.empty")
                .test_support()
                .flex()
                .flex_col()
                .items_start()
                .gap(space::SM)
                .child(format!("{} is disabled on this device.", provider.name))
                .map(|p| match scope {
                    Some(scope) => p.child(
                        ui::button(
                            "chat.configureProvider",
                            format!("Configure {}", provider.name),
                            cx,
                        )
                        .test_support()
                        .role(Role::Button)
                        .tab_index(0)
                        .on_hint_click(move |_, window, cx| {
                            crate::settings::open_agent(scope.clone(), provider.id, window, cx)
                        }),
                    ),
                    None => p.child("Reconnect to the host to configure this provider."),
                })
                .into_any_element();
        }
        let past = self
            .past
            .iter()
            .flat_map(|(_, p)| p.read(cx).value.iter().flatten());
        let mut past: Vec<&Past> = past
            .filter(|p| enabled && p.owned && !p.archived())
            .collect();
        past.sort_by_key(|p| std::cmp::Reverse(p.modified));
        let rows: Vec<_> = past
            .into_iter()
            .take(PAST)
            .enumerate()
            .map(|(i, p)| {
                let (cwd, id, provider) = (s.repo.clone(), p.id.clone(), s.provider);
                ui::row(("chat.past", i), false, cx)
                    .test_support()
                    .aria_label(SharedString::from(p.title.clone()))
                    .h(theme::scale(px(28.)))
                    .on_hint_click(cx.listener(move |this, _, window, cx| {
                        let chat = this.session.read(cx);
                        if chat.is_mirror()
                            || !Path::new(&cwd).is_dir()
                            || crate::chat::session::has_draft(&this.session, cx)
                            || !chat.is_new(cx)
                            || crate::chat::open(cx)
                                .iter()
                                .any(|(.., s)| s.read(cx).shows(&id, cx))
                        {
                            crate::chat::resume(cwd.clone(), provider, id.clone(), cx);
                        } else if crate::chat::provider_config(cx).shows(provider) {
                            let id = id.clone();
                            this.session
                                .update(cx, |s, cx| s.open_past(provider, id, cx));
                            this.focus(window, cx);
                        }
                    }))
                    .child(div().flex_1().min_w_0().truncate().child(p.title.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(age(now() - p.modified as i64 / 1000)),
                    )
            })
            .collect();
        let hint = |key: &'static str, what: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(space::XS)
                .child(ui::kbd(key, cx))
                .child(what)
        };
        let recent = (!rows.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .w_full()
                .pt(space::XL)
                .child(
                    div()
                        .px(space::MD)
                        .pb(space::XS)
                        .text_size(text::label())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child("Recent conversations"),
                )
                .children(rows)
        });
        div()
            .id("chat.empty")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::MD)
            .w_full()
            .children(recent)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(space::LG)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(hint("/", "commands"))
                    .child(hint("@", "files"))
                    .child(hint("Enter", "sends"))
                    .child(hint("Shift Enter", "new line")),
            )
            .into_any_element()
    }

    pub(in crate::chat::view) fn footer(&self, cx: &App) -> Option<AnyElement> {
        let t = theme(cx);
        let chat = self.session.read(cx);
        let s = chat.current().map(|s| s.read(cx))?;
        if s.tasks.is_empty() {
            return None;
        }
        let stops = crate::chat::connected(chat, cx) && !s.lacks.contains(&Piece::StopTask);
        let tasks = s.tasks.iter().enumerate().map(|(i, task)| {
            let (chat, entry, id) = (
                self.session.clone(),
                s.entry_id().to_owned(),
                task.id.clone(),
            );
            div()
                .id(("chat.task", i))
                .test_support()
                .aria_label(SharedString::from(format!(
                    "Background: {}",
                    task.description
                )))
                .flex()
                .items_center()
                .gap(space::MD)
                .h(size::control())
                .overflow_hidden()
                .text_size(text::small())
                .child(ui::icon_slot(ui::spinner(t.muted)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(t.muted)
                        .child(task.description.clone()),
                )
                .when(stops, |d| {
                    d.child(
                        ui::button(("chat.task.stop", i), "Stop", cx)
                            .test_support()
                            .on_hint_click(move |_, _, cx| {
                                crate::chat::command(
                                    &chat,
                                    ChatAction::StopTask {
                                        entry: entry.clone(),
                                        task: id.clone(),
                                    },
                                    cx,
                                );
                            }),
                    )
                })
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(space::SM)
                .children(tasks)
                .into_any_element(),
        )
    }

    pub(in crate::chat::view) fn working_overlay(&self, cx: &App) -> Option<AnyElement> {
        let t = theme(cx);
        let chat = self.session.read(cx);
        let s = chat.current().map(|s| s.read(cx))?;
        if !s.busy() {
            return None;
        }
        let status = if s.is_waiting() {
            "Waiting for your response".into()
        } else if s.state == State::Starting {
            "Starting agent".into()
        } else {
            s.items
                .iter()
                .skip(s.history)
                .rev()
                .take_while(|item| !matches!(item, Item::End { .. }))
                .find_map(|item| match item {
                    Item::Tool(tool)
                        if matches!(tool.status.as_deref(), Some("pending" | "in_progress")) =>
                    {
                        let summary = tool_summary_in(tool, Some(&s.spec.repo), Some(96));
                        (!summary.is_empty()).then_some(summary)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| "Working".into())
        };
        let icon = if s.is_waiting() {
            Icon::Question.size(control::SMALL_ICON).into_any_element()
        } else {
            ui::spinner(t.accent).into_any_element()
        };
        let status = SharedString::from(status);
        let pill = div()
            .id("chat.working")
            .test_support()
            .aria_label(status.clone())
            .flex()
            .items_center()
            .min_w_0()
            .max_w_full()
            .overflow_hidden()
            .gap(space::SM)
            .h(size::status())
            .px(space::MD)
            .rounded(radius::PILL)
            .bg(t.popover_bg)
            .border_1()
            .border_color(t.panel_edge)
            .shadow(t.shadow.clone())
            .text_size(text::small())
            .text_color(t.muted)
            .child(ui::icon_slot(icon))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(status.clone().test_text(status)),
            );
        Some(pill.into_any_element())
    }
}
