use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

use detached_core::backend::Question;
use gpui_kit::base::{SelectableText, TestSupportExt};
use gpui_kit::component::input::{Enter, InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, Focusable, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, div, prelude::FluentBuilder,
};
use kernel::activity::Activity;
use kernel::session::Answer;
use kernel::waiting::{Entry, Kind as WaitingKind, Waiting};
use kernel::workspace::Workspace;

use super::{mission_peek::kbd_on_primary, waiting_hud};
use crate::shell::rails::section_label;
use crate::shell::{self, data};
use crate::ui::key_hints::HintClick;
use crate::ui::overlay::{Kind, Layer, size};
use crate::ui::theme::{mono, segment};
use crate::ui::{self, Icon, Signal, space, text, theme};
use crate::{chat, waiting};

pub(crate) const ID: &str = "popup.ask";

#[derive(Default)]
struct Response {
    options: BTreeSet<usize>,
    other: Option<(Entity<InputState>, Subscription)>,
}

pub(super) struct AskSheet {
    native: bool,
    key: Option<String>,
    index: usize,
    slide_gen: usize,
    picked: HashMap<String, BTreeMap<usize, Response>>,
    auto_close: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl AskSheet {
    pub(super) fn new(key: Option<String>, native: bool, cx: &mut Context<Self>) -> Self {
        let _subs = vec![
            cx.observe(&Waiting::global(cx), |_, _, cx| cx.notify()),
            cx.observe(&Workspace::global(cx), |_, _, cx| cx.notify()),
        ];
        Self {
            native,
            key,
            index: 0,
            slide_gen: 0,
            picked: HashMap::new(),
            auto_close: None,
            _subs,
        }
    }

    fn items<'a>(&self, window: &Window, cx: &'a App) -> Vec<&'a Entry> {
        if self.native {
            shell::desktop_waiting(cx).collect()
        } else {
            shell::waiting_entries(window, cx).collect()
        }
    }

    fn current(&self, items: &[&Entry]) -> Option<usize> {
        self.key
            .as_ref()
            .and_then(|key| items.iter().position(|entry| waiting::key(entry) == *key))
            .or_else(|| (!items.is_empty()).then(|| self.index.min(items.len() - 1)))
    }

    fn selected(&self, window: &Window, cx: &App) -> Option<Entry> {
        let key = self.key.as_ref()?;
        self.items(window, cx)
            .into_iter()
            .find(|entry| waiting::key(entry) == *key)
            .cloned()
    }

    fn answers(
        &self,
        id: &str,
        questions: &[Question],
        cx: &App,
    ) -> Option<BTreeMap<String, String>> {
        questions
            .iter()
            .enumerate()
            .map(|(i, q)| {
                let response = self.picked.get(id).and_then(|answers| answers.get(&i));
                let options = response
                    .into_iter()
                    .flat_map(|r| r.options.iter().map(|&i| q.options[i].label.as_str()));
                let typed = response
                    .and_then(|r| r.other.as_ref())
                    .map(|(input, _)| input.read(cx).value());
                let mut parts = options
                    .chain(typed.as_deref().map(str::trim).filter(|s| !s.is_empty()))
                    .collect::<Vec<_>>();
                if response.is_none()
                    && !q.multi
                    && let Some(first) = q.options.first()
                {
                    parts.push(&first.label);
                }
                (!parts.is_empty()).then(|| (q.question.clone(), parts.join(", ")))
            })
            .collect()
    }

    fn question_fields(&self, id: &str, questions: &[Question], cx: &Context<Self>) -> AnyElement {
        let t = theme(cx);
        div()
            .flex()
            .flex_col()
            .gap(space::MD)
            .children(questions.iter().enumerate().map(|(i, q)| {
                let picked = self.picked.get(id).and_then(|answers| answers.get(&i));
                let multi = q.multi;
                let input = picked
                    .and_then(|r| r.other.as_ref())
                    .map(|(input, _)| input);
                let question_id = id.to_owned();
                div()
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .child(q.question.clone())
                    .children(q.options.iter().enumerate().map(|(o, option)| {
                        let on = picked.map_or(!multi && o == 0, |r| r.options.contains(&o));
                        let id = question_id.clone();
                        ui::row(
                            SharedString::from(format!("ask.sheet.option.{i}.{o}")),
                            on,
                            cx,
                        )
                        .test_support()
                        .aria_label(option.label.clone())
                        .aria_selected(on)
                        .flex_col()
                        .items_start()
                        .child(option.label.clone())
                        .when(!option.description.is_empty(), |row| {
                            row.child(
                                div()
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child(option.description.clone()),
                            )
                        })
                        .on_hint_click(cx.listener(
                            move |this, _, _, cx| {
                                let picked = this
                                    .picked
                                    .entry(id.clone())
                                    .or_default()
                                    .entry(i)
                                    .or_default();
                                if !multi {
                                    picked.options.clear();
                                    picked.other = None;
                                }
                                if !picked.options.remove(&o) {
                                    picked.options.insert(o);
                                }
                                cx.notify();
                            },
                        ))
                    }))
                    .when(!self.native && input.is_none(), |row| {
                        let id = question_id.clone();
                        row.child(
                            ui::quiet_button(("ask.sheet.other", i), "Other…", cx)
                                .test_support()
                                .on_hint_click(cx.listener(move |this, _, window, cx| {
                                    let picked = this
                                        .picked
                                        .entry(id.clone())
                                        .or_default()
                                        .entry(i)
                                        .or_default();
                                    if !multi {
                                        picked.options.clear();
                                    }
                                    let input = cx.new(|cx| {
                                        InputState::new(window, cx).placeholder("Type your answer…")
                                    });
                                    let sub = cx
                                        .subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify());
                                    input.update(cx, |input, cx| input.focus(window, cx));
                                    picked.other = Some((input, sub));
                                    cx.notify();
                                })),
                        )
                    })
                    .when_some(input, |row, input| {
                        row.child(
                            div()
                                .id(("ask.sheet.input", i))
                                .test_support()
                                .capture_action(cx.listener(|this, _: &Enter, w, cx| {
                                    cx.stop_propagation();
                                    if let Some(entry) = this.selected(w, cx) {
                                        this.act_allow(&entry, w, cx);
                                    }
                                }))
                                .child(ui::input(input, cx).aria_label("Your answer")),
                        )
                    })
            }))
            .into_any_element()
    }

    fn advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.slide_gen += 1;
        if !self.native && shell::waiting_entries(window, cx).next().is_none() {
            self.auto_close = Some(cx.spawn_in(window, async move |_, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(450))
                    .await;
                cx.update(|w, cx| {
                    if shell::overlay_active(w, cx).as_deref() == Some(ID)
                        && shell::waiting_entries(w, cx).next().is_none()
                    {
                        shell::close_overlay(w, cx);
                    }
                })
                .ok();
            }));
        }
        cx.notify();
    }

    fn step(&mut self, delta: isize, window: &Window, cx: &mut Context<Self>) {
        let items = self.items(window, cx);
        if let Some(i) = self.current(&items).filter(|_| items.len() > 1) {
            self.index = (i as isize + delta).rem_euclid(items.len() as isize) as usize;
            self.key = Some(waiting::key(items[self.index]));
            self.slide_gen += 1;
            cx.notify();
        }
    }

    fn act_allow(&mut self, entry: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        match &entry.kind {
            WaitingKind::Ask {
                question: false, ..
            } => {
                if data::answer(entry, Answer::Once, cx) {
                    self.advance(window, cx);
                }
            }
            WaitingKind::Ask { id, session, .. } => {
                let Some((_, _, questions)) = session
                    .upgrade()
                    .and_then(|s| data::ask_item(s.read(cx), id))
                else {
                    return;
                };
                if self.native && questions.iter().any(|q| q.options.is_empty()) {
                    waiting_hud::open_sheet(Some(waiting::key(entry)), cx);
                } else if let Some(answers) = self.answers(id, questions, cx)
                    && data::answer_questions(entry, answers, cx)
                {
                    self.picked.remove(id);
                    self.advance(window, cx);
                }
            }
            WaitingKind::Fix { .. } => data::act_on_fix(entry, true, cx),
            WaitingKind::Doc { .. } => {
                if self.native {
                    let entry = entry.clone();
                    cx.defer(move |cx| {
                        waiting_hud::dismiss(cx);
                        if let Some(main) = shell::main_window(cx) {
                            main.update(cx, |_, w, _| w.activate_window()).ok();
                            cx.activate(true);
                        }
                        data::update_stale_doc(&entry, cx);
                    });
                } else {
                    shell::close_overlay(window, cx);
                    data::update_stale_doc(entry, cx);
                }
            }
        }
    }

    fn act_always(&mut self, entry: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            entry.kind,
            WaitingKind::Ask {
                question: false,
                ..
            }
        ) && data::answer(entry, Answer::Always, cx)
        {
            self.advance(window, cx);
        }
    }

    fn act_deny(&mut self, entry: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        match &entry.kind {
            WaitingKind::Ask { id, .. } => {
                if data::answer(entry, Answer::Rejected, cx) {
                    self.picked.remove(id);
                    self.advance(window, cx);
                }
            }
            WaitingKind::Fix { .. } => data::act_on_fix(entry, false, cx),
            WaitingKind::Doc { path, .. } => {
                let (repo, path) = (waiting::repo_key(entry), path.clone());
                if self.native {
                    if let Some(main) = shell::main_window(cx) {
                        main.update(cx, |_, w, cx| shell::ignore_stale_doc(repo, path, w, cx))
                            .ok();
                    }
                } else {
                    shell::ignore_stale_doc(repo, path, window, cx);
                }
                self.advance(window, cx);
            }
        }
    }

    fn handle_key(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = &e.keystroke.modifiers;
        if m.control
            || m.alt
            || m.platform
            || self
                .picked
                .values()
                .flat_map(|answers| answers.values())
                .any(|r| {
                    r.other.as_ref().is_some_and(|(input, _)| {
                        input.read(cx).focus_handle(cx).is_focused(window)
                    })
                })
        {
            return false;
        }
        match e.keystroke.key.as_str() {
            "a" => {
                if let Some(entry) = self.selected(window, cx) {
                    self.act_allow(&entry, window, cx);
                }
                true
            }
            "w" => {
                if let Some(entry) = self.selected(window, cx) {
                    self.act_always(&entry, window, cx);
                }
                true
            }
            "d" => {
                if let Some(entry) = self.selected(window, cx) {
                    self.act_deny(&entry, window, cx);
                }
                true
            }
            "left" => {
                self.step(-1, window, cx);
                true
            }
            "right" => {
                self.step(1, window, cx);
                true
            }
            _ => false,
        }
    }

    fn render_header(&self, me: Entity<Self>, window: &Window, cx: &App) -> AnyElement {
        let t = theme(cx);
        let items = self.items(window, cx);
        let (dot, kicker, tag) = match self.current(&items) {
            Some(idx) => {
                let entry = items[idx];
                let (label, _, signal) = waiting::label(entry, cx);
                let kicker = if self.native {
                    format!("Needs you · {}", items.len())
                } else {
                    format!("Needs you · {} of {}", idx + 1, items.len())
                };
                (signal, kicker, label)
            }
            None => (Signal::Ready, "Needs you · 0 remaining".into(), "Caught up"),
        };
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
                    .items_center()
                    .gap(space::MD)
                    .min_w_0()
                    .child(ui::signal_dot(dot, cx))
                    .child(
                        div()
                            .id("ask.sheet.kicker")
                            .test_support()
                            .aria_label(kicker.clone())
                            .text_size(text::title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(kicker),
                    )
                    .when(!self.native, |d| {
                        d.child(
                            div()
                                .font_family(mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(tag),
                        )
                    }),
            )
            .when(items.len() > 1, |h| {
                h.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::XS)
                        .child(
                            ui::quiet_button("ask.sheet.prev", "←", cx)
                                .test_support()
                                .h(segment::height())
                                .on_hint_click(move |_, w, cx| {
                                    prev_me.update(cx, |v, cx| v.step(-1, w, cx));
                                }),
                        )
                        .child(
                            ui::quiet_button("ask.sheet.next", "→", cx)
                                .test_support()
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

impl Render for AskSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let items = self.items(window, cx);
        let padding = if self.native { space::MD } else { space::XL };
        let Some(index) = self.current(&items) else {
            self.key = None;
            return div()
                .id("ask.sheet")
                .test_support()
                .flex()
                .flex_col()
                .child(
                    div().p(space::XL).child(
                        ui::card(div(), cx)
                            .id("ask.sheet.empty")
                            .test_support()
                            .aria_label("All caught up")
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(space::SM)
                            .p(space::XXL)
                            .child(ui::signal_dot(Signal::Ready, cx))
                            .child(
                                div()
                                    .text_size(text::title())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child("Queue clear"),
                            )
                            .child(
                                div()
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child("All waiting items answered."),
                            ),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(space::XL)
                        .py(space::MD)
                        .border_t_1()
                        .border_color(t.line)
                        .bg(t.card)
                        .child(
                            div()
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child("0 waiting"),
                        )
                        .child(
                            ui::primary_button("ask.sheet.done", "Done", cx)
                                .test_support()
                                .h(segment::height())
                                .px(space::LG)
                                .on_hint_click(|_, w, cx| crate::shell::close_overlay(w, cx)),
                        ),
                )
                .into_any_element();
        };

        self.index = index;
        let entry = items[index];
        self.key = Some(waiting::key(entry));
        self.auto_close = None;
        let (title, _, _) = waiting::label(entry, cx);
        let meta = waiting::detail(entry, cx);
        let owner = waiting::owner(entry, cx);
        let workspace = data::workspace_label_in(
            entry.scope.as_ref(),
            owner.as_ref().map(|(ws, _)| ws.as_str()),
            cx,
        );
        let mut checkout = data::checkout_label_in(entry.scope.as_ref(), &entry.repo, cx);
        let mut scope = None;
        let mut always = false;
        let mut can_submit = true;
        let mut primary = "Open";
        let mut secondary = "Dismiss";
        let mut detail = div().flex().flex_col().gap(space::SM);
        match &entry.kind {
            WaitingKind::Ask {
                id,
                session,
                question,
                ..
            } => {
                if let Some(session) = session.upgrade() {
                    let s = session.read(cx);
                    checkout = data::checkout_label_in(entry.scope.as_ref(), &s.spec.repo, cx);
                    if let Some((tool, rule, questions)) = data::ask_item(s, id) {
                        if *question {
                            secondary = "Skip";
                            let handoff =
                                self.native && questions.iter().any(|q| q.options.is_empty());
                            primary = if handoff {
                                "Answer in Detached"
                            } else {
                                "Send answer"
                            };
                            can_submit = handoff || self.answers(id, questions, cx).is_some();
                            detail = detail.child(self.question_fields(id, questions, cx));
                        } else {
                            let rule = rule.or_else(|| s.ask_rule(id));
                            always = rule.is_some();
                            can_submit = !data::council_blocked(tool);
                            primary = "Allow once";
                            secondary = "Deny";
                            scope = rule.map(|rule| format!("Always allows {rule}."));
                            let command = chat::ask_input(tool)
                                .map(|(text, _)| text)
                                .or_else(|| tool.title.clone())
                                .unwrap_or_default();
                            detail = detail
                                .child(section_label("Whole command / action", cx))
                                .child(
                                    ui::card_inset(div(), cx)
                                        .id("ask.sheet.command")
                                        .test_support()
                                        .aria_label(command.clone())
                                        .max_h(space::PAGE * 6.)
                                        .overflow_y_scroll()
                                        .px(space::MD)
                                        .py(space::SM)
                                        .font_family(mono(cx))
                                        .text_size(text::small())
                                        .child(SelectableText::new("ask.sheet.cmdText", command)),
                                );
                        }
                    }
                }
            }
            WaitingKind::Fix { review, .. } => {
                can_submit = review.mergeable;
                primary = "Merge fix";
                secondary = "Dismiss fix";
                detail = detail.child(format!("Fix branch · {}", review.branch));
            }
            WaitingKind::Doc { details, .. } => {
                primary = "Update doc";
                secondary = "Ignore";
                detail = detail.child(data::stale_detail(details));
                if !details.covers.is_empty() {
                    detail = detail.child(details.covers.join(" · "));
                }
            }
        }
        let online = entry
            .scope
            .as_ref()
            .is_none_or(|id| chat::route(id, cx).is_some_and(|scope| scope.is_connected()));
        can_submit &= online;
        always &= online;
        let merge_available =
            !matches!(&entry.kind, WaitingKind::Fix { review, .. } if !review.mergeable);
        let main_block = ui::card(div(), cx)
            .flex()
            .flex_col()
            .gap(space::SM)
            .p(padding)
            .child(
                div()
                    .text_size(text::title())
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(title)
                    .when(waiting::has_remote(cx), |d| {
                        d.child(waiting::machine_pill("ask.sheet.machine", entry, cx))
                    }),
            )
            .child(
                div()
                    .text_size(text::label())
                    .font_family(mono(cx))
                    .text_color(t.muted)
                    .child(meta),
            )
            .child(detail);
        let (deny, allow, permit, open) =
            (entry.clone(), entry.clone(), entry.clone(), entry.clone());
        let foot_right = div()
            .flex()
            .items_center()
            .gap(space::SM)
            .when(!self.native, |d| {
                let label = if matches!(&entry.kind, WaitingKind::Fix { .. }) {
                    "Diff"
                } else {
                    "Open"
                };
                d.child(
                    ui::quiet_button("ask.sheet.open", label, cx)
                        .test_support()
                        .h(segment::height())
                        .on_hint_click(move |_, w, cx| {
                            shell::close_overlay(w, cx);
                            waiting::open(&open, cx);
                        }),
                )
            })
            .child(
                ui::quiet_button("ask.sheet.deny", secondary, cx)
                    .test_support()
                    .h(segment::height())
                    .gap(space::XS)
                    .when(
                        online || matches!(entry.kind, WaitingKind::Doc { .. }),
                        |b| {
                            b.on_hint_click(
                                cx.listener(move |this, _, w, cx| this.act_deny(&deny, w, cx)),
                            )
                        },
                    )
                    .when(!self.native, |b| b.child(ui::kbd("D", cx))),
            )
            .when(always, |d| {
                d.child(
                    ui::button("ask.sheet.always", "Always", cx)
                        .test_support()
                        .h(segment::height())
                        .gap(space::XS)
                        .on_hint_click(
                            cx.listener(move |this, _, w, cx| this.act_always(&permit, w, cx)),
                        )
                        .when(!self.native, |b| b.child(ui::kbd("W", cx))),
                )
            })
            .when(merge_available, |d| {
                d.child(
                    ui::primary_button("ask.sheet.allow", primary, cx)
                        .test_support()
                        .h(segment::height())
                        .px(space::LG)
                        .gap(space::XS)
                        .when(can_submit, |b| {
                            b.on_hint_click(
                                cx.listener(move |this, _, w, cx| this.act_allow(&allow, w, cx)),
                            )
                        })
                        .when(!can_submit, |b| b.opacity(0.5).cursor_default())
                        .when(!self.native, |b| b.child(kbd_on_primary("A", cx))),
                )
            });

        let meta_grid = div()
            .grid()
            .grid_cols(2)
            .gap(space::MD)
            .child(
                ui::card(div(), cx)
                    .id("ask.sheet.workspace")
                    .test_support()
                    .aria_label(workspace.clone())
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .p(padding)
                    .child(section_label("Workspace", cx))
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.fg)
                            .child(workspace),
                    ),
            )
            .child(
                ui::card(div(), cx)
                    .id("ask.sheet.checkout")
                    .test_support()
                    .aria_label(checkout.clone())
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .p(padding)
                    .child(section_label("Checkout", cx))
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.fg)
                            .child(checkout),
                    ),
            );

        let always_card = scope.map(|scope| {
            ui::card(div(), cx)
                .id("ask.sheet.alwaysScope")
                .test_support()
                .aria_label(scope.clone())
                .flex()
                .flex_col()
                .gap(space::XS)
                .p(padding)
                .child(section_label("What \"Always\" allows", cx))
                .child(div().text_size(text::small()).text_color(t.fg).child(scope))
        });

        let body = ui::appear(
            ("ask.slide", self.slide_gen),
            div()
                .id("ask.sheet.scroll")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(padding)
                .gap(space::MD)
                .child(main_block)
                .child(meta_grid)
                .children(always_card),
            4.,
            ui::motion::FAST,
        );

        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .when(self.native, |d| d.justify_end())
            .when(!self.native, |d| d.justify_between())
            .gap(space::MD)
            .px(padding)
            .py(space::MD)
            .border_t_1()
            .border_color(t.line)
            .bg(t.card)
            .when(!self.native, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::XS)
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(ui::kbd("Esc", cx))
                        .child("close"),
                )
            })
            .child(foot_right);

        div()
            .id("ask.sheet")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .when(self.native, |d| {
                let key = self.key.clone();
                d.size_full()
                    .bg(t.panel_bg)
                    .text_color(t.fg)
                    .text_size(text::body())
                    .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            cx.defer(waiting_hud::dismiss);
                            cx.stop_propagation();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .p(space::MD)
                            .child(self.render_header(cx.entity(), window, cx))
                            .child(
                                ui::quiet_button("waiting.hud.open", "Open Detached", cx)
                                    .test_support()
                                    .on_hint_click(move |_, _, cx| {
                                        waiting_hud::open_sheet(key.clone(), cx);
                                    }),
                            )
                            .child(
                                ui::icon_button("waiting.hud.close", Icon::Close, cx)
                                    .test_support()
                                    .aria_label("Hide Needs you")
                                    .on_hint_click(|_, _, cx| cx.defer(waiting_hud::dismiss)),
                            ),
                    )
            })
            .child(body)
            .child(footer)
            .into_any_element()
    }
}

pub(crate) fn open(key: Option<String>, window: &mut Window, cx: &mut App) {
    if let Some(key) = &key
        && !shell::waiting_entries(window, cx).any(|entry| waiting::key(entry) == *key)
    {
        return;
    }
    let view = cx.new(|cx| AskSheet::new(key, false, cx));
    let header_view = view.clone();
    let body_view = view.clone();
    let key_view = view.clone();
    let layer = Layer::new(ID, "Needs you", Kind::sheet(size::SHEET), move |_, _| {
        body_view.clone().into_any_element()
    })
    .watch(&view)
    .header(move |w, cx| {
        header_view
            .read(cx)
            .render_header(header_view.clone(), w, cx)
    })
    .on_key(move |e, w, cx| key_view.update(cx, |v, cx| v.handle_key(e, w, cx)));
    crate::shell::open_overlay(layer, window, cx);
}

pub(crate) fn toggle(window: &mut Window, cx: &mut App) {
    if crate::shell::overlay_active(window, cx).as_deref() == Some(ID) {
        crate::shell::close_overlay(window, cx);
        return;
    }
    if shell::waiting_entries(window, cx).next().is_none() {
        Activity::global(cx).update(cx, |a, cx| a.say("Nothing waiting for you", false, cx));
        return;
    }
    open(None, window, cx);
}

pub(crate) fn open_for_session(session_id: &str, window: &mut Window, cx: &mut App) {
    let key = data::session_asks(Workspace::get(cx).id(), session_id, cx)
        .next()
        .map(waiting::key);
    if let Some(key) = key {
        open(Some(key), window, cx);
    }
}
