mod actions;
mod mission;
mod questions;
mod review;

use detached_core::backend::{Question, Tool};
use detached_core::sessions::mission::Brief;
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, Role,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px, relative,
};
use kernel::council::launch;
use kernel::session::Answer;
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::theme::{chat as size, control};
use ui::{self, Icon, radius, space, text, theme};

pub(super) use review::Choice;

use super::ChatView;
use super::format::{
    DiffLine, ask_diff_in, ask_input, assembly_lines, capitalize, council_lines, diff_text,
    fold_diff, fold_input, kind, render_diff, resolved_ask_summary, tool_title_in,
};
use super::layout::file_context_menu;
use super::transcript::RowCtx;
use crate::util::folder_name;

struct AskFlags {
    asking: bool,
    council: bool,
    assembly: bool,
    work: bool,
    plan: bool,
    define: bool,
    finish_session: bool,
    jira: bool,
    forge: bool,
    resume_plan: bool,
    blocked: bool,
}

struct AskMeta {
    flags: AskFlags,
    open: bool,
    title: String,
    state: String,
    tool_title: String,
    place: String,
    place_path: String,
    said: Vec<String>,
    item_aria: SharedString,
    brief: Option<Brief>,
}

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
        let t = theme(cx);
        let meta = self.ask_meta(tool, answer, questions, cx);
        let resolved_open = !meta.open && self.open_resolved_asks.contains(id);
        let resolved_toggle = (!meta.open)
            .then(|| self.ask_resolved_toggle((i, id), &meta, tool, answer, questions.len(), cx));
        if !meta.open && !resolved_open {
            let row = div()
                .id(("chat.item", i))
                .test_support()
                .aria_label(meta.item_aria)
                .w_full()
                .min_w_0()
                .children(resolved_toggle);
            return self.attach_ask_file_menu(id, tool, ctx, row, cx);
        }
        let pane_h = ctx.pane_h;
        let input_max_h = if pane_h > Pixels::ZERO {
            (pane_h - size::ask_chrome())
                .max(size::control())
                .min(size::ask_input_max())
        } else {
            size::ask_input_max()
        };
        let (header_detail, input_block) =
            self.ask_input_block((i, id), tool, &meta, input_max_h, cx);
        let mission_block = meta
            .brief
            .as_ref()
            .map(|brief| self.ask_mission_block((i, id), brief, input_max_h, cx));
        let always_note = meta.open.then_some(always).flatten().map(|rule| {
            let text = format!("Always allows {rule}.");
            div()
                .id(("chat.ask.always", i))
                .test_support()
                .aria_label(SharedString::from(text.clone()))
                .text_size(text::small())
                .text_color(t.muted)
                .child(text)
        });
        let qs = self.question_state(id, meta.open, questions, cx);
        let tabs = self.ask_page_tabs((i, id), questions, &qs, cx);
        let rows = self.ask_question_rows((i, id), answer, questions, &qs, cx);
        let buttons = self.ask_buttons((i, id), &meta, always, questions, &qs, cx);
        let hint = self.ask_hint((i, id), &qs, cx);
        let progress = qs.paged.then(|| {
            let text = format!("{}/{}", qs.answered_count, questions.len());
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
        let mut place_row = Some(ask_place_row(
            i,
            meta.open,
            &meta.place,
            &meta.place_path,
            cx,
        ));
        let header = meta
            .open
            .then(|| self.ask_header(i, &meta, progress, place_row.take(), cx));
        let lines = meta
            .said
            .into_iter()
            .map(|l| div().text_size(text::small()).text_color(t.muted).child(l));
        let body = div()
            .flex()
            .flex_col()
            .gap(space::MD)
            .px(space::LG)
            .when(!meta.open, |d| d.pt(space::MD))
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
        let footer = ask_footer(meta.open, &meta.state, buttons, hint, cx);
        let max_h = if pane_h > Pixels::ZERO {
            pane_h
        } else {
            window.viewport_size().height * 0.55
        };
        let root = ask_card(
            AskCard {
                i,
                open: meta.open,
                item_aria: meta.item_aria,
                max_h,
                header,
                body,
                footer,
                resolved_toggle,
            },
            cx,
        );
        self.attach_ask_file_menu(id, tool, ctx, root, cx)
    }

    fn ask_meta(&self, tool: &Tool, answer: Answer, questions: &[Question], cx: &App) -> AskMeta {
        let flags = ask_flags(tool, questions);
        let brief = tool
            .input
            .as_ref()
            .filter(|_| tool.kind.as_deref() == Some("mission"))
            .and_then(|i| serde_json::from_value::<Brief>(i["brief"].clone()).ok());
        let session_repo = self.session.read(cx).repo.clone();
        let tool_title = tool_title_in(tool, Some(&session_repo), None).unwrap_or_default();
        let title = ask_title(&flags, tool, brief.is_some(), questions.len());
        let repo = tool
            .input
            .as_ref()
            .and_then(|input| input["repo"].as_str())
            .filter(|_| flags.define || flags.forge);
        let (place, place_path) = match repo {
            Some(path) => (folder_name(path).to_string(), path.to_owned()),
            None => self.ask_place(cx),
        };
        let state = ask_state(&flags, tool, answer);
        let said = if flags.council {
            let checkout = crate::chat::chat_place(self.session.read(cx), cx);
            council_lines(tool, Some(&checkout))
        } else if flags.assembly {
            assembly_lines(tool)
        } else {
            vec![]
        };
        let detail_lines: String = said.iter().map(|l| format!(" {l}")).collect();
        let detail = if tool_title.is_empty() && flags.asking {
            tool.input
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default()
        } else {
            tool_title.clone()
        };
        let item_aria = SharedString::from(format!("{title}: {detail}{detail_lines} {state}"));
        AskMeta {
            flags,
            open: answer == Answer::Waiting,
            title,
            state,
            tool_title,
            place,
            place_path,
            said,
            item_aria,
            brief,
        }
    }

    fn attach_ask_file_menu(
        &self,
        id: &str,
        tool: &Tool,
        ctx: &RowCtx,
        mut el: ObservedElement<Stateful<Div>>,
        cx: &App,
    ) -> AnyElement {
        if let Some(loc) = self.file_of(tool, cx) {
            let local = self.session.read(cx).scope().is_local();
            let ask_focus = ctx.focus.get(&format!("chat.ask.focus.{id}")).cloned();
            el = el
                .relative()
                .when_some(ask_focus, |d, f| d.track_focus(&f))
                .on_context_menu(move |_| file_context_menu(&loc, local));
        }
        el.into_any_element()
    }

    fn ask_resolved_toggle(
        &self,
        (i, id): (usize, &str),
        meta: &AskMeta,
        tool: &Tool,
        answer: Answer,
        questions_len: usize,
        cx: &App,
    ) -> ObservedElement<Stateful<Div>> {
        let t = theme(cx);
        let resolved_open = self.open_resolved_asks.contains(id);
        let summary = resolved_ask_summary(
            answer,
            tool,
            &meta.tool_title,
            questions_len,
            meta.brief.is_some(),
            meta.flags.resume_plan,
        );
        let (icon_color, icon) = match answer {
            Answer::Once | Answer::Always | Answer::Auto => (t.success, Icon::Check),
            Answer::Rejected => (t.muted, Icon::Close),
            _ => (t.muted, Icon::Minus),
        };
        let tip = format!("{summary} · {} · {}", meta.place, meta.state);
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
    }

    fn ask_input_block(
        &self,
        (i, id): (usize, &str),
        tool: &Tool,
        meta: &AskMeta,
        input_max_h: Pixels,
        cx: &App,
    ) -> (Option<ObservedElement<Stateful<Div>>>, Option<Div>) {
        let t = theme(cx);
        let f = &meta.flags;
        let session_repo = &self.session.read(cx).repo;
        let diff = (f.asking && !f.council && !f.assembly)
            .then(|| ask_diff_in(tool, Some(session_repo)))
            .flatten();
        let body =
            (f.asking && !f.council && !f.assembly && meta.brief.is_none() && diff.is_none())
                .then(|| ask_input(tool))
                .flatten();
        let diff_has_file_header = diff.as_ref().and_then(|d| d.first()).is_some_and(|(k, s)| {
            *k == DiffLine::Header && (s.starts_with("---") || s.starts_with("+++"))
        });
        let header_detail = (!f.forge
            && !meta.tool_title.is_empty()
            && !diff_has_file_header
            && Some(meta.tool_title.as_str()) != body.as_ref().map(|(s, _)| s.as_str()))
        .then(|| {
            div()
                .id(("chat.ask.detail", i))
                .test_support()
                .aria_label(SharedString::from(meta.tool_title.clone()))
                .text_size(text::small())
                .font_family(theme::mono(cx))
                .whitespace_normal()
                .child(meta.tool_title.clone())
        });
        let expanded = self.expanded_asks.contains(id);
        let input_block =
            if let Some(lines) = diff {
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
                div().flex().flex_col().gap(space::XS).child(code).children(
                    toggle.map(|label| self.ask_more_button((i, id), label, expanded, cx)),
                )
            });
        (header_detail, input_block)
    }

    fn ask_header(
        &self,
        i: usize,
        meta: &AskMeta,
        progress: Option<ObservedElement<Stateful<Div>>>,
        place_row: Option<ObservedElement<Stateful<Div>>>,
        cx: &App,
    ) -> Div {
        let name = self.session.read(cx).provider.name;
        let title_tip = format!("Requested by {name}");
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
                    .aria_label(SharedString::from(meta.title.clone()))
                    .aria_description(SharedString::from(title_tip))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .tooltip(move |window, cx| Tooltip::new(tt.clone()).build(window, cx))
                    .child(meta.title.clone()),
            )
            .children(progress)
            .children(place_row)
    }
}

fn ask_flags(tool: &Tool, questions: &[Question]) -> AskFlags {
    let plan = tool.kind.as_deref() == Some(kernel::session::plan_loop::KIND);
    AskFlags {
        asking: questions.is_empty(),
        council: tool.kind.as_deref() == Some(launch::KIND),
        assembly: tool.kind.as_deref() == Some(kernel::workset::assembly::KIND),
        work: tool.kind.as_deref() == Some(kernel::session::work::KIND),
        plan,
        define: tool.kind.as_deref() == Some(kernel::proc::DEFINE),
        finish_session: tool.kind.as_deref() == Some(kernel::finish::KIND),
        jira: tool.kind.as_deref() == Some(kernel::jira::ACT_KIND),
        forge: tool.kind.as_deref() == Some(kernel::forge::ACT_KIND),
        resume_plan: plan
            && tool
                .input
                .as_ref()
                .is_some_and(|i| i["resume_reason"].is_string()),
        blocked: tool.input.as_ref().and_then(|i| i["blocked"].as_bool()) == Some(true),
    }
}

fn ask_title(f: &AskFlags, tool: &Tool, has_brief: bool, questions_len: usize) -> String {
    match (f.council, f.assembly, f.asking) {
        (true, _, _) => "Start Council".into(),
        (_, true, _) => "Assemble session".into(),
        _ if f.work => "Start worker".into(),
        _ if f.define => "Define process".into(),
        _ if f.finish_session => "Finish session".into(),
        _ if f.jira => {
            let tracker = tool
                .input
                .as_ref()
                .and_then(|i| i["tracker"].as_str())
                .unwrap_or("Jira");
            format!("Update {tracker}")
        }
        _ if f.forge => tool
            .title
            .as_deref()
            .filter(|t| !t.is_empty())
            .map_or_else(|| "Run forge action".into(), capitalize),
        _ if f.resume_plan => "Continue plan loop".into(),
        _ if f.plan => "Start plan loop".into(),
        _ if has_brief => "Approve mission scope".into(),
        (_, _, true) => format!("Allow {}", kind(tool)),
        _ if questions_len > 1 => "Questions".into(),
        _ => "Question".into(),
    }
}

fn ask_state(f: &AskFlags, tool: &Tool, answer: Answer) -> String {
    let base = match answer {
        Answer::Waiting => "waiting",
        Answer::Once if !f.asking => "answered",
        Answer::Once => "allowed",
        Answer::Always => "always allowed",
        Answer::Rejected => "denied",
        Answer::Gone => "no answer",
        Answer::Auto => "allowed automatically",
    };
    let state = match (f.council, f.assembly, f.jira, answer) {
        (true, _, _, Answer::Once) => "started",
        (true, _, _, Answer::Always) => {
            "started; agents start a Council without asking from now on"
        }
        (true, _, _, Answer::Rejected)
        | (_, true, _, Answer::Rejected)
        | (_, _, true, Answer::Rejected) => "declined",
        _ => base,
    };
    if !f.define {
        return state.to_string();
    }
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
}

fn ask_place_row(
    i: usize,
    open: bool,
    place: &str,
    place_path: &str,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let t = theme(cx);
    let place_tip = place_path.to_owned();
    div()
        .id(("chat.ask.place", i))
        .test_support()
        .aria_label(SharedString::from(place.to_owned()))
        .aria_description(SharedString::from(place_path.to_owned()))
        .flex_initial()
        .min_w_0()
        .when(open, |d| d.max_w(relative(0.5)))
        .truncate()
        .text_size(text::small())
        .font_weight(FontWeight::NORMAL)
        .text_color(t.muted)
        .tooltip(move |window, cx| Tooltip::new(place_tip.clone()).build(window, cx))
        .child(place.to_owned())
}

struct AskCard {
    i: usize,
    open: bool,
    item_aria: SharedString,
    max_h: Pixels,
    header: Option<Div>,
    body: Div,
    footer: Option<AnyElement>,
    resolved_toggle: Option<ObservedElement<Stateful<Div>>>,
}

fn ask_card(card: AskCard, cx: &App) -> ObservedElement<Stateful<Div>> {
    let t = theme(cx);
    if card.open {
        div()
            .id(("chat.item", card.i))
            .test_support()
            .aria_label(card.item_aria)
            .flex()
            .flex_col()
            .max_h(card.max_h)
            .overflow_hidden()
            .rounded(radius::FIELD)
            .bg(t.card)
            .children(card.header)
            .child(ui::pinned(card.body, card.footer, cx))
    } else {
        let details = div()
            .flex()
            .flex_col()
            .max_h(card.max_h)
            .overflow_hidden()
            .rounded(radius::FIELD)
            .bg(t.card)
            .child(ui::pinned(card.body, card.footer, cx));
        div()
            .id(("chat.item", card.i))
            .test_support()
            .aria_label(card.item_aria)
            .flex()
            .flex_col()
            .gap(space::XS)
            .w_full()
            .min_w_0()
            .children(card.resolved_toggle)
            .child(details)
    }
}

fn ask_footer(
    open: bool,
    state: &str,
    buttons: Option<Div>,
    hint: Option<ObservedElement<Stateful<Div>>>,
    cx: &App,
) -> Option<AnyElement> {
    let t = theme(cx);
    (buttons.is_some() || !open).then(|| {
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
                        .child(state.to_owned()),
                )
            })
            .into_any_element()
    })
}
