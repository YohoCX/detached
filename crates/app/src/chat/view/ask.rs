mod review;

use std::path::PathBuf;

use detached_core::backend::{Question, Tool};
use detached_core::sessions::mission::Brief;
use gpui_kit::base::{Button, ObservedElement, TestSupportExt};
use gpui_kit::component::input::Enter;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, Role,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px, relative, transparent_black,
};
use kernel::calls::AskAnswer;
use kernel::council::launch;
use kernel::session::Answer;
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::theme::{chat as size, control};
use ui::{self, Icon, radius, space, text, theme};

pub(super) use review::Choice;

use super::ChatView;
use super::format::{
    self, DiffLine, MissionItem, ask_diff_in, ask_input, assembly_lines, capitalize, council_lines,
    diff_text, fold_diff, fold_input, kind, mission_layout, render_diff, resolved_ask_summary,
    tool_title_in,
};
use super::transcript::RowCtx;
use crate::files;
use crate::util::folder_name;

impl ChatView {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn ask(
        &self,
        (i, id): (usize, &str),
        tool: &Tool,
        answer: Answer,
        always: Option<&str>,
        questions: &[Question],
        ctx: &RowCtx,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let pane_h = ctx.pane_h;
        let t = theme(cx);
        let asking = questions.is_empty();
        let state = match answer {
            Answer::Waiting => "waiting",
            Answer::Once if !asking => "answered",
            Answer::Once => "allowed",
            Answer::Always => "always allowed",
            Answer::Rejected => "denied",
            Answer::Gone => "no answer",
            Answer::Auto => "allowed automatically",
        };
        let council = tool.kind.as_deref() == Some(launch::KIND);
        let assembly = tool.kind.as_deref() == Some(kernel::workset::assembly::KIND);
        let work = tool.kind.as_deref() == Some(kernel::session::work::KIND);
        let plan = tool.kind.as_deref() == Some(kernel::session::plan_loop::KIND);
        let define = tool.kind.as_deref() == Some(kernel::proc::DEFINE);
        let finish_session = tool.kind.as_deref() == Some(kernel::finish::KIND);
        let jira = tool.kind.as_deref() == Some(kernel::jira::ACT_KIND);
        let forge = tool.kind.as_deref() == Some(kernel::forge::ACT_KIND);
        let resume_plan = plan
            && tool
                .input
                .as_ref()
                .is_some_and(|i| i["resume_reason"].is_string());
        let blocked = tool.input.as_ref().and_then(|i| i["blocked"].as_bool()) == Some(true);
        let brief = tool
            .input
            .as_ref()
            .filter(|_| tool.kind.as_deref() == Some("mission"))
            .and_then(|i| serde_json::from_value::<Brief>(i["brief"].clone()).ok());
        let state = match (council, assembly, jira, answer) {
            (true, _, _, Answer::Once) => "started",
            (true, _, _, Answer::Always) => {
                "started; agents start a Council without asking from now on"
            }
            (true, _, _, Answer::Rejected)
            | (_, true, _, Answer::Rejected)
            | (_, _, true, Answer::Rejected) => "declined",
            _ => state,
        };
        let session_repo = self.session.read(cx).repo.clone();
        let name = self.session.read(cx).provider.name;
        let tool_title = tool_title_in(tool, Some(&session_repo), None).unwrap_or_default();
        let title = match (council, assembly, asking) {
            (true, _, _) => "Start Council".into(),
            (_, true, _) => "Assemble session".into(),
            _ if work => "Start worker".into(),
            _ if define => "Define process".into(),
            _ if finish_session => "Finish session".into(),
            _ if jira => {
                let tracker = tool
                    .input
                    .as_ref()
                    .and_then(|i| i["tracker"].as_str())
                    .unwrap_or("Jira");
                format!("Update {tracker}")
            }
            _ if forge => tool
                .title
                .as_deref()
                .filter(|t| !t.is_empty())
                .map_or_else(|| "Run forge action".into(), capitalize),
            _ if resume_plan => "Continue plan loop".into(),
            _ if plan => "Start plan loop".into(),
            _ if brief.is_some() => "Approve mission scope".into(),
            (_, _, true) => format!("Allow {}", kind(tool)),
            _ if questions.len() > 1 => "Questions".into(),
            _ => "Question".into(),
        };
        let repo = tool
            .input
            .as_ref()
            .and_then(|input| input["repo"].as_str())
            .filter(|_| define || forge);
        let (place, place_path) = match repo {
            Some(path) => (folder_name(path).to_string(), path.to_owned()),
            None => self.ask_place(cx),
        };
        let state = if define {
            let receipt = tool.output.as_ref();
            let source = match answer {
                Answer::Once | Answer::Always => "Allowed by the owner".into(),
                Answer::Rejected => "Declined by the owner".into(),
                Answer::Auto => receipt.and_then(|r| r["mode"].as_str()).map_or_else(
                    || state.to_string(),
                    |mode| format!("Allowed by {mode} mode"),
                ),
                _ => state.to_string(),
            };
            let at = receipt
                .and_then(|r| r["at"].as_i64())
                .map(crate::util::when);
            let outcome = receipt.and_then(|r| r["result"].as_str());
            [Some(source.as_str()), at.as_deref(), outcome]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ")
        } else {
            state.to_string()
        };
        let said = if council {
            let checkout = crate::chat::chat_place(self.session.read(cx), cx);
            council_lines(tool, Some(&checkout))
        } else if assembly {
            assembly_lines(tool)
        } else {
            vec![]
        };
        let detail_lines: String = said.iter().map(|l| format!(" {l}")).collect();
        let detail = if tool_title.is_empty() && asking {
            tool.input
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default()
        } else {
            tool_title.clone()
        };
        let open = answer == Answer::Waiting;
        let resolved_open = !open && self.open_resolved_asks.contains(id);
        let ask_file = self.file_of(&kind(tool), &format::title(tool), tool, cx);
        let local = self.session.read(cx).scope().is_local();
        let ask_focus = ask_file
            .as_ref()
            .and_then(|_| ctx.focus.get(&format!("chat.ask.focus.{id}")).cloned());
        let attach_file_menu = |mut el: ObservedElement<Stateful<Div>>| {
            if let Some(loc) = ask_file {
                let abs = ui::menu::checkout_path(&loc.repo, &loc.path);
                let path = PathBuf::from(&abs);
                el = el
                    .relative()
                    .when_some(ask_focus, |d, f| d.track_focus(&f))
                    .on_context_menu(move |_| {
                        let mut menu = ui::Menu::default().item("Open", {
                            let loc = loc.clone();
                            move |_, cx| kernel::nav::open(cx, loc.clone())
                        });
                        if local {
                            menu = menu
                                .item(files::REVEAL_LABEL, files::reveal_menu_item(path.clone()));
                        }
                        menu.separator()
                            .item("Copy Path", ui::menu::copy_path(&abs))
                    });
            }
            el.into_any_element()
        };
        let item_aria = SharedString::from(format!("{title}: {detail}{detail_lines} {state}"));
        let resolved_toggle = (!open).then(|| {
            let summary = resolved_ask_summary(
                answer,
                tool,
                &tool_title,
                questions.len(),
                brief.is_some(),
                resume_plan,
            );
            let (icon_color, icon) = match answer {
                Answer::Once | Answer::Always | Answer::Auto => (t.success, Icon::Check),
                Answer::Rejected => (t.muted, Icon::Close),
                _ => (t.muted, Icon::Minus),
            };
            let tip = format!("{summary} · {place} · {state}");
            let tip_for_tt = tip.clone();
            let (me, ask_id) = (self.me.clone(), id.to_string());
            ui::pressable(("chat.ask.toggle", i))
                .test_support()
                .role(Role::Button)
                .aria_label(SharedString::from(summary.clone()))
                .aria_description(SharedString::from(tip))
                .aria_expanded(resolved_open)
                .flex()
                .items_center()
                .overflow_hidden()
                .h(size::status())
                .gap(space::SM)
                .px(space::MD)
                .rounded(radius::WIDGET)
                .text_size(text::small())
                .text_color(t.muted)
                .cursor_pointer()
                .hover(|s| s.bg(t.hover).text_color(t.fg))
                .tooltip(move |window, cx| Tooltip::new(tip_for_tt.clone()).build(window, cx))
                .on_hint_click(move |_, _, cx| {
                    me.update(cx, |this, cx| {
                        if !this.open_resolved_asks.remove(&ask_id) {
                            this.open_resolved_asks.insert(ask_id.clone());
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .child(ui::icon_slot(
                    div()
                        .text_color(icon_color)
                        .child(icon.size(control::SMALL_ICON)),
                ))
                .child(
                    div()
                        .id(("chat.ask.title", i))
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(summary),
                )
                .child(ui::icon_slot(
                    if resolved_open {
                        Icon::Down
                    } else {
                        Icon::Chevron
                    }
                    .size(control::SMALL_ICON),
                ))
        });
        if !open && !resolved_open {
            let row = div()
                .id(("chat.item", i))
                .test_support()
                .aria_label(item_aria)
                .w_full()
                .min_w_0()
                .children(resolved_toggle);
            return attach_file_menu(row);
        }
        let place_tip = place_path.clone();
        let place_row = div()
            .id(("chat.ask.place", i))
            .test_support()
            .aria_label(SharedString::from(place.clone()))
            .aria_description(SharedString::from(place_path))
            .flex_initial()
            .min_w_0()
            .when(open, |d| d.max_w(relative(0.5)))
            .truncate()
            .text_size(text::small())
            .font_weight(FontWeight::NORMAL)
            .text_color(t.muted)
            .tooltip(move |window, cx| Tooltip::new(place_tip.clone()).build(window, cx))
            .child(place);
        let lines = said
            .into_iter()
            .map(|l| div().text_size(text::small()).text_color(t.muted).child(l));
        let diff = (asking && !council && !assembly)
            .then(|| ask_diff_in(tool, Some(&session_repo)))
            .flatten();
        let body = (asking && !council && !assembly && brief.is_none() && diff.is_none())
            .then(|| ask_input(tool))
            .flatten();
        let diff_has_file_header = diff.as_ref().and_then(|d| d.first()).is_some_and(|(k, s)| {
            *k == DiffLine::Header && (s.starts_with("---") || s.starts_with("+++"))
        });
        let header_detail = (!forge
            && !tool_title.is_empty()
            && !diff_has_file_header
            && Some(tool_title.as_str()) != body.as_ref().map(|(s, _)| s.as_str()))
        .then(|| {
            div()
                .id(("chat.ask.detail", i))
                .test_support()
                .aria_label(SharedString::from(tool_title.clone()))
                .text_size(text::small())
                .font_family(theme::mono(cx))
                .whitespace_normal()
                .child(tool_title)
        });
        let expanded = self.expanded_asks.contains(id);
        let input_max_h = if pane_h > Pixels::ZERO {
            (pane_h - size::ask_chrome())
                .max(size::control())
                .min(size::ask_input_max())
        } else {
            size::ask_input_max()
        };
        let more = |label: String| {
            let (me, ask_id) = (self.me.clone(), id.to_string());
            div().flex().child(
                ui::quiet_button(("chat.ask.more", i), label.clone(), cx)
                    .role(Role::Button)
                    .aria_label(SharedString::from(label))
                    .aria_expanded(expanded)
                    .test_support()
                    .on_hint_click(move |_, _, cx| {
                        me.update(cx, |this, cx| {
                            if !this.expanded_asks.remove(&ask_id) {
                                this.expanded_asks.insert(ask_id.clone());
                            }
                            cx.notify();
                        })
                        .ok();
                    }),
            )
        };
        let input_block = if let Some(lines) = diff {
            let (shown, toggle) = match fold_diff(&lines) {
                Some((preview, more)) => (
                    if expanded { lines } else { preview },
                    Some(if expanded { "Show less".into() } else { more }),
                ),
                None => (lines, None),
            };
            Some((
                diff_text(&shown),
                render_diff(&shown, cx).into_any_element(),
                toggle,
            ))
        } else {
            body.map(|(full_text, full)| {
                let (shown, toggle) = match (!full).then(|| fold_input(&full_text)).flatten() {
                    Some((preview, more)) => (
                        if expanded { full_text } else { preview },
                        Some(if expanded { "Show less".into() } else { more }),
                    ),
                    None => (full_text, None),
                };
                let el = div()
                    .whitespace_normal()
                    .child(shown.clone())
                    .into_any_element();
                (shown, el, toggle)
            })
        }
        .map(|(aria, content, toggle)| {
            let code = div()
                .id(("chat.ask.input", i))
                .test_support()
                .aria_label(SharedString::from(aria))
                .max_h(input_max_h)
                .overflow_y_scroll()
                .px(space::MD)
                .py(space::SM)
                .rounded(radius::ITEM)
                .bg(t.code_block_bg)
                .text_size(theme::doc::code())
                .line_height(theme::scale(px(18.)))
                .font_family(theme::mono(cx))
                .child(content);
            div()
                .flex()
                .flex_col()
                .gap(space::XS)
                .child(code)
                .children(toggle.map(&more))
        });
        let mission_block = brief.map(|brief| {
            let layout = mission_layout(&brief);
            let toggle = (!layout.secondary.is_empty())
                .then(|| more(if expanded { "Show less" } else { "Show more" }.into()));
            let mut aria_parts: Vec<String> = layout
                .primary
                .iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect();
            for w in &layout.workers {
                aria_parts.push(format!("Worker: {}", w.label));
            }
            for p in &layout.loops {
                aria_parts.push(format!("Plan loop: {}", p.label));
            }
            if expanded {
                for (k, v) in &layout.secondary {
                    aria_parts.push(format!("{k}: {v}"));
                }
            }
            let aria = aria_parts.join("\n");
            let kv = |(k, v): (String, String)| {
                div()
                    .flex()
                    .items_start()
                    .gap(space::SM)
                    .min_w_0()
                    .child(
                        div()
                            .flex_none()
                            .w(size::mission_key())
                            .text_size(text::small())
                            .text_color(t.muted)
                            .font_weight(FontWeight::MEDIUM)
                            .child(k),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(text::small())
                            .whitespace_normal()
                            .child(v),
                    )
            };
            let item_group = |kind_id: &'static str,
                              label: &'static str,
                              items: Vec<MissionItem>| {
                (!items.is_empty()).then(|| {
                    div()
                        .flex()
                        .items_start()
                        .gap(space::SM)
                        .min_w_0()
                        .child(
                            div()
                                .flex_none()
                                .w(size::mission_key())
                                .text_size(text::small())
                                .text_color(t.muted)
                                .font_weight(FontWeight::MEDIUM)
                                .child(label),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .flex_col()
                                .gap(space::XXS)
                                .min_w_0()
                                .children(items.into_iter().enumerate().map(|(idx, item)| {
                                    let row_id = SharedString::from(format!("{kind_id}.{i}.{idx}"));
                                    let tip = item.tip.clone();
                                    div()
                                        .id(row_id)
                                        .test_support()
                                        .aria_label(SharedString::from(item.label.clone()))
                                        .when_some(tip, |d, tip| {
                                            let tt = tip.clone();
                                            d.aria_description(SharedString::from(tip)).tooltip(
                                                move |window, cx| {
                                                    Tooltip::new(tt.clone()).build(window, cx)
                                                },
                                            )
                                        })
                                        .min_w_0()
                                        .truncate()
                                        .text_size(text::small())
                                        .child(item.label)
                                })),
                        )
                })
            };
            let workers_label = if layout.workers.len() == 1 {
                "Worker"
            } else {
                "Workers"
            };
            let loops_label = if layout.loops.len() == 1 {
                "Plan loop"
            } else {
                "Plan loops"
            };
            let primary_rows = layout.primary.into_iter().map(&kv);
            let workers_row = item_group("chat.ask.worker", workers_label, layout.workers);
            let loops_row = item_group("chat.ask.loop", loops_label, layout.loops);
            let secondary_rows = if expanded {
                layout.secondary.into_iter().map(&kv).collect()
            } else {
                Vec::new()
            };
            div()
                .flex()
                .flex_col()
                .gap(space::XS)
                .child(
                    div()
                        .id(("chat.ask.input", i))
                        .test_support()
                        .aria_label(SharedString::from(aria))
                        .max_h(input_max_h)
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(space::XS)
                        .children(primary_rows)
                        .children(workers_row)
                        .children(loops_row)
                        .children(secondary_rows),
                )
                .children(toggle)
        });
        let always_note = open.then_some(always).flatten().map(|rule| {
            let text = format!("Always allows {rule}.");
            div()
                .id(("chat.ask.always", i))
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .text_size(text::small())
                .text_color(t.muted)
                .child(text)
        });
        let choices = self.picked.get(id);
        let button = |btn: &'static str, label: &'static str, primary: bool, answer: Answer| {
            let (session, ask_id) = (self.session.clone(), id.to_string());
            let b = match primary {
                true => ui::primary_button((btn, i), label, cx),
                false => ui::button((btn, i), label, cx),
            };
            b.role(Role::Button)
                .aria_label(label)
                .test_support()
                .on_hint_click(move |_, _, cx| {
                    Self::reply(&session, &ask_id, AskAnswer::Permission(answer), cx);
                })
        };
        let interactive = open && crate::chat::connected(self.session.read(cx), cx);
        let complete = interactive && self.answers(id, questions, cx).is_some();
        let last = questions.len().saturating_sub(1);
        let paged = open && last > 0;
        let page = self.pages.get(id).copied().unwrap_or(0).min(last);
        let answered = |q: usize| {
            choices.and_then(|c| c.get(q)).is_some_and(|c| {
                let typed = c.other.as_ref().map(|(input, _)| input.read(cx).value());
                !c.options.is_empty() || typed.is_some_and(|t| !t.trim().is_empty())
            })
        };
        let next = (page + 1..=last).chain(0..page).find(|&q| !answered(q));
        let answered_count = (0..questions.len()).filter(|q| answered(*q)).count();
        let skip = if paged { "Skip all" } else { "Skip" };
        let turn = |q: usize| {
            let (me, ask_id) = (self.me.clone(), id.to_string());
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                me.update(cx, |v, cx| {
                    v.pages.insert(ask_id.clone(), q);
                    v.ask_needs_answer = None;
                    cx.notify();
                })
                .ok();
            }
        };
        let tabs = paged.then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap(space::XS)
                .children(questions.iter().enumerate().map(|(q, question)| {
                    let label = match question.header.is_empty() {
                        true => format!("{}", q + 1),
                        false => question.header.clone(),
                    };
                    let id = SharedString::from(format!("chat.page.{i}.{q}"));
                    ui::pill_capped(id, label.clone(), size::page_tab_max())
                        .px(space::MD)
                        .rounded(radius::ITEM)
                        .border_color(transparent_black())
                        .text_color(t.muted)
                        .hover(|s| s.bg(t.hover).text_color(t.fg))
                        .role(Role::Tab)
                        .aria_label(SharedString::from(label))
                        .aria_toggled((q == page).into())
                        .test_support()
                        .gap(space::XS)
                        .when(q == page, |b| b.bg(t.active_bg).text_color(t.fg))
                        .when(answered(q), |b| {
                            b.child(ui::icon_slot(Icon::Check.size(control::SMALL_ICON)))
                        })
                        .on_hint_click(turn(q))
                }))
        });
        let rows = questions.iter().enumerate();
        let rows = rows
            .filter(|&(q, _)| !paged || q == page)
            .map(|(q, question)| {
                let choice = choices.and_then(|choices| choices.get(q));
                let input = choice
                    .and_then(|c| c.other.as_ref())
                    .map(|(input, _)| input);
                let options = question.options.iter().enumerate().map(|(o, c)| {
                    let on = choice.is_some_and(|c| c.options.contains(&o));
                    let (me, multi, ask_id) = (self.me.clone(), question.multi, id.to_string());
                    crate::util::option_chip(
                        SharedString::from(format!("chat.option.{i}.{q}.{o}")),
                        c,
                        on,
                        multi,
                        None,
                        cx,
                    )
                    .test_support()
                    .when(interactive, |b| {
                        b.on_hint_click(move |_, _, cx| {
                            me.update(cx, |v, cx| {
                                v.pick(&ask_id, q, o, multi, cx);
                                if let Some(next) = next.filter(|_| !multi) {
                                    v.pages.insert(ask_id.clone(), next);
                                }
                            })
                            .ok();
                        })
                    })
                });
                let (me, ask_id) = (self.me.clone(), id.to_string());
                let listed = question.options.iter().any(|o| !o.description.is_empty());
                let other = interactive.then(|| {
                    let multi = question.multi;
                    let button = Button::new(SharedString::from(format!("chat.other.{i}.{q}")))
                        .accessibility_label("Other…")
                        .aria_expanded(input.is_some())
                        .justify_start()
                        .px(space::MD)
                        .map(|b| match listed {
                            true => b.w_full().py(space::SM).rounded(radius::ITEM),
                            false => b.py(space::XS).rounded(radius::PILL),
                        })
                        .text_size(text::small())
                        .bg(t.card_inset)
                        .when(input.is_some(), |d| {
                            d.bg(t.active_bg).shadow(vec![ui::marker(cx)])
                        })
                        .hover(|s| s.bg(t.hover))
                        .child("Other…");
                    ui::key_hints::hint_button(button, "Other…", true, move |_, window, cx| {
                        me.update(cx, |this, cx| {
                            this.edit_other(&ask_id, q, multi, window, cx)
                        })
                        .ok();
                    })
                });
                let field = input.filter(|_| open).map(|input| {
                    let (me, input_state, ask_id) =
                        (self.me.clone(), input.clone(), id.to_string());
                    div()
                        .id(SharedString::from(format!("chat.other.input.{i}.{q}")))
                        .test_support()
                        .capture_action(move |_: &Enter, window, cx| {
                            cx.stop_propagation();
                            if !input_state.read(cx).value().trim().is_empty() {
                                me.update(cx, |this, cx| match next {
                                    Some(q) => {
                                        this.pages.insert(ask_id.clone(), q);
                                        cx.notify();
                                    }
                                    None => this.submit_questions(&ask_id, window, cx),
                                })
                                .ok();
                            }
                        })
                        .child(ui::input(input, cx).aria_label("Your answer"))
                });
                let answered = input
                    .filter(|_| answer == Answer::Once)
                    .map(|input| input.read(cx).value())
                    .filter(|value| !value.trim().is_empty())
                    .map(|value| {
                        div()
                            .text_color(t.muted)
                            .child(format!("Other: {}", value.trim()))
                    });
                div()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .when(!paged && !question.header.is_empty(), |d| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("chat.question.header.{i}.{q}")))
                                .test_support()
                                .min_w_0()
                                .truncate()
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child(question.header.clone()),
                        )
                    })
                    .child(div().child(question.question.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(space::SM)
                            .children(options)
                            .children(other),
                    )
                    .children(field)
                    .children(answered)
            });
        let rows: Vec<_> = rows.collect();
        let buttons = interactive.then(|| {
            let b = div().flex().flex_wrap().justify_end().gap(space::MD);
            match asking {
                true if resume_plan => b
                    .child(button(
                        "chat.loop.decline",
                        "Decline",
                        false,
                        Answer::Rejected,
                    ))
                    .child(button(
                        "chat.loop.resume",
                        "Continue plan loop",
                        true,
                        Answer::Once,
                    )),
                true if plan => b
                    .child(button(
                        "chat.loop.decline",
                        "Decline",
                        false,
                        Answer::Rejected,
                    ))
                    .child(button(
                        "chat.loop.start",
                        "Start plan loop",
                        true,
                        Answer::Once,
                    )),
                true if work => b
                    .child(button(
                        "chat.work.decline",
                        "Decline",
                        false,
                        Answer::Rejected,
                    ))
                    .child(button(
                        "chat.work.start",
                        "Start worker",
                        true,
                        Answer::Once,
                    )),
                true if assembly => b
                    .child(button(
                        "chat.assemble.decline",
                        "Decline",
                        false,
                        Answer::Rejected,
                    ))
                    .child(button("chat.assemble", "Add worktrees", true, Answer::Once)),
                true if jira => b
                    .child(button(
                        "chat.jira.decline",
                        "Decline",
                        false,
                        Answer::Rejected,
                    ))
                    .child(button("chat.jira.approve", "Approve", true, Answer::Once)),
                true if council && blocked => b.child(button(
                    "chat.council.decline",
                    "Decline",
                    false,
                    Answer::Rejected,
                )),
                true if council => {
                    let always = button("chat.council.always", "Always", false, Answer::Always);
                    b.child(button(
                        "chat.council.decline",
                        "Decline",
                        false,
                        Answer::Rejected,
                    ))
                    .child(always)
                    .child(button(
                        "chat.council.start",
                        "Start",
                        true,
                        Answer::Once,
                    ))
                }
                true => b
                    .child(button("chat.deny", "Deny", false, Answer::Rejected))
                    .when(always.is_some(), |b| {
                        b.child(button("chat.always", "Always allow", false, Answer::Always))
                    })
                    .child(button("chat.allow", "Allow once", true, Answer::Once)),
                false if paged && !complete => {
                    let (me, ask_id) = (self.me.clone(), id.to_string());
                    let multi = questions.get(page).is_some_and(|q| q.multi);
                    b.child(button("chat.deny", skip, false, Answer::Rejected))
                        .child(
                            ui::primary_button(("chat.next", i), "Next", cx)
                                .min_w(size::ask_action_min())
                                .justify_center()
                                .role(Role::Button)
                                .aria_label("Next")
                                .test_support()
                                .tab_index(0)
                                .on_hint_click(move |_, window, cx| {
                                    me.update(cx, |v, cx| {
                                        if let Some(next) = next {
                                            v.pages.insert(ask_id.clone(), next);
                                            v.ask_needs_answer = None;
                                            cx.notify();
                                        } else {
                                            v.ask_needs_answer = Some(ask_id.clone());
                                            v.edit_other(&ask_id, page, multi, window, cx);
                                        }
                                    })
                                    .ok();
                                }),
                        )
                }
                false => {
                    let (me, ask_id) = (self.me.clone(), id.to_string());
                    let submit = ui::primary_button(("chat.allow", i), "Send answer", cx)
                        .min_w(size::ask_action_min())
                        .justify_center()
                        .role(Role::Button)
                        .aria_label("Send answer")
                        .when(complete, |b| {
                            b.on_hint_click(move |_, window, cx| {
                                me.update(cx, |this, cx| {
                                    this.submit_questions(&ask_id, window, cx)
                                })
                                .ok();
                            })
                        })
                        .when(!complete, |b| b.opacity(0.5).cursor_default());
                    b.child(button("chat.deny", skip, false, Answer::Rejected))
                        .child(ui::disabled(submit, !complete).test_support())
                }
            }
        });
        let hint = (paged && interactive)
            .then(|| {
                if !answered(page) && self.ask_needs_answer.as_deref() == Some(id) {
                    Some((
                        t.warning,
                        SharedString::from("Choose an option or enter an answer to continue."),
                    ))
                } else if answered_count > 0 {
                    let unit = if answered_count == 1 {
                        "answer"
                    } else {
                        "answers"
                    };
                    Some((
                        t.muted,
                        SharedString::from(format!(
                            "Skip all discards {answered_count} entered {unit}."
                        )),
                    ))
                } else {
                    None
                }
            })
            .flatten()
            .map(|(color, text)| {
                let tip = text.clone();
                div()
                    .id(("chat.ask.hint", i))
                    .test_support()
                    .aria_label(text.clone())
                    .h(size::ask_hint())
                    .flex()
                    .items_center()
                    .min_w_0()
                    .truncate()
                    .text_size(text::small())
                    .text_color(color)
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child(text)
            });
        let max_h = if pane_h > Pixels::ZERO {
            pane_h
        } else {
            window.viewport_size().height * 0.55
        };
        let progress = paged.then(|| {
            let text = format!("{answered_count}/{}", questions.len());
            div()
                .id(("chat.ask.progress", i))
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .flex_none()
                .text_size(text::small())
                .font_weight(FontWeight::NORMAL)
                .text_color(t.muted)
                .child(text)
        });
        let mut place_row = Some(place_row);
        let title_tip = format!("Requested by {name}");
        let header = open.then(|| {
            let tt = title_tip.clone();
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(space::SM)
                .min_w_0()
                .px(space::LG)
                .pt(space::MD)
                .pb(space::SM)
                .font_weight(FontWeight::SEMIBOLD)
                .child(ui::signal_dot(ui::Signal::Wait, cx))
                .child(
                    div()
                        .id(("chat.ask.title", i))
                        .test_support()
                        .aria_label(SharedString::from(title.clone()))
                        .aria_description(SharedString::from(title_tip))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .tooltip(move |window, cx| Tooltip::new(tt.clone()).build(window, cx))
                        .child(title.clone()),
                )
                .children(progress)
                .children(place_row.take())
        });
        let body = div()
            .flex()
            .flex_col()
            .gap(space::MD)
            .px(space::LG)
            .when(!open, |d| d.pt(space::MD))
            .pb(space::MD)
            .children(place_row.take())
            .children(header_detail)
            .children(input_block)
            .children(mission_block)
            .children(lines)
            .children(tabs)
            .when(!rows.is_empty(), |d| {
                d.child(div().flex().flex_col().gap(space::LG).children(rows))
            })
            .children(always_note);
        let footer = (buttons.is_some() || !open).then(|| {
            let actions = buttons.map(|buttons| {
                let row = div().flex().items_center().gap(space::MD).min_w_0();
                match hint {
                    Some(hint) => row.child(hint.flex_1()).child(buttons.flex_none()),
                    None => row.justify_end().child(buttons),
                }
            });
            div()
                .flex()
                .flex_col()
                .gap(space::SM)
                .px(space::LG)
                .py(space::SM)
                .children(actions)
                .when(!open, |b| {
                    b.child(
                        div()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(state.clone()),
                    )
                })
                .into_any_element()
        });
        if open {
            let card = div()
                .id(("chat.item", i))
                .test_support()
                .aria_label(item_aria)
                .flex()
                .flex_col()
                .max_h(max_h)
                .overflow_hidden()
                .rounded(radius::FIELD)
                .bg(t.card)
                .children(header)
                .child(ui::pinned(body, footer, cx));
            attach_file_menu(card)
        } else {
            let details = div()
                .flex()
                .flex_col()
                .max_h(max_h)
                .overflow_hidden()
                .rounded(radius::FIELD)
                .bg(t.card)
                .child(ui::pinned(body, footer, cx));
            let row = div()
                .id(("chat.item", i))
                .test_support()
                .aria_label(item_aria)
                .flex()
                .flex_col()
                .gap(space::XS)
                .w_full()
                .min_w_0()
                .children(resolved_toggle)
                .child(details);
            attach_file_menu(row)
        }
    }
}
