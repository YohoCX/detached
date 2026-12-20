use std::path::{Path, PathBuf};
use std::rc::Rc;

use detached_core::backend::Tool;
use detached_core::host::Act;
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, Role, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div,
    prelude::FluentBuilder, px, relative,
};
use kernel::chat::Chat;
use kernel::doc::Location;
use kernel::session::Item;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::theme::{chat as size, control};
use ui::{self, Icon, radius, space, text, theme};

use super::super::format::{
    is_command_tool, is_streaming_thought, kind, output, resolve_file, thought_tail, title,
};
use super::super::{At, ChatView};
use super::RowCtx;
use crate::files;
use crate::shell::popups::{QuickLookItem, open_quick_look};

impl ChatView {
    pub(in crate::chat::view) fn item(
        &self,
        i: usize,
        (at, item): (At, &Item),
        grouped: bool,
        ctx: &RowCtx,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let t = theme(cx);
        let first_line = |text: String| match text.split_once('\n') {
            Some((first, _)) => format!("{}…", first.trim_end()),
            None => text,
        };
        let mono_font = theme::mono(cx);
        let line = |label: String, icon: AnyElement, name: String, detail: String| {
            let detail = SharedString::from(detail);
            let name = SharedString::from(name);
            let name_tip = name.clone();
            self.row(i, label)
                .flex()
                .items_center()
                .overflow_hidden()
                .h(size::status())
                .gap(space::SM)
                .when(!grouped, |d| d.px(space::MD))
                .rounded(radius::WIDGET)
                .text_size(text::small())
                .text_color(t.muted)
                .child(icon)
                .child(
                    div()
                        .id(("chat.tool.name", i))
                        .test_support()
                        .flex_shrink(1.)
                        .max_w(size::tool_name_max())
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .tooltip(move |window, cx| Tooltip::new(name_tip.clone()).build(window, cx))
                        .child(name),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(mono_font.clone())
                        .child(detail.clone().test_text(detail)),
                )
        };
        let session = self.session.read(cx).sessions[at.0].entity_id();
        let local = self.session.read(cx).scope().is_local();
        match item {
            Item::User(text) => self.user(i, text.clone(), cx),
            Item::Text(text) => {
                let (label, md, body) = match self.texts.get(&(session, at.1)) {
                    Some(entry) => (
                        entry.source.clone(),
                        Some(entry.md.clone()),
                        entry.md.clone().into_any_element(),
                    ),
                    None => {
                        let source = SharedString::from(text.clone());
                        let body = div().max_w(size::PROSE).child(source.clone());
                        (source, None, body.into_any_element())
                    }
                };
                let folder = PathBuf::from(&self.session.read(cx).repo);
                let scope_id = self.session.read(cx).scope().clone();
                let mut row = self
                    .row(i, label)
                    .text_size(theme::doc::body())
                    .line_height(relative(theme::doc::LINE_HEIGHT))
                    .text_color(t.fg)
                    .child(body);
                if let Some(md) = md {
                    let bounds =
                        Rc::new(std::cell::Cell::new(gpui_kit::Bounds::<Pixels>::default()));
                    let record = bounds.clone();
                    row = row
                        .relative()
                        .on_key_down(move |e, window, cx| {
                            if ui::menu::is_trigger(e)
                                && let Some(url) = files::first_agent_file_link(md.read(cx).links())
                                && let Some(scope) = Workspace::get(cx).scope_in(&scope_id).cloned()
                                && let Some(menu) = files::agent_link_menu(
                                    scope,
                                    folder.clone(),
                                    None,
                                    true,
                                    url.to_owned(),
                                    cx,
                                )
                            {
                                let b = bounds.get();
                                menu.show(
                                    gpui_kit::point(b.left() + space::MD, b.bottom()),
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            }
                        })
                        .child(
                            canvas(move |b, _, _| record.set(b), |_, _, _, _| {})
                                .absolute()
                                .inset_0(),
                        );
                }
                row.into_any_element()
            }
            Item::Thought(text) => {
                let chat = self.session.read(cx);
                let streaming = is_streaming_thought(chat, at, cx);
                let thought_key = (session, at.1);
                let expanded = self.expanded_thoughts.contains(&thought_key);
                let preview = first_line(text.trim().to_owned());
                let me = self.me.clone();
                let header = ui::pressable(("chat.thought", i))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(if streaming { "Thinking" } else { "Thought" })
                    .aria_expanded(expanded)
                    .min_w_0()
                    .overflow_hidden()
                    .h(size::status())
                    .gap(space::SM)
                    .when(!grouped, |d| d.px(space::MD))
                    .rounded(radius::WIDGET)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .cursor_pointer()
                    .hover(|s| s.bg(t.hover).text_color(t.fg))
                    .on_hint_click(move |_, _, cx| {
                        me.update(cx, |this, cx| {
                            if !this.expanded_thoughts.remove(&thought_key) {
                                this.expanded_thoughts.insert(thought_key);
                            }
                            cx.notify();
                        })
                        .ok();
                    })
                    .child(ui::icon_slot(
                        if expanded { Icon::Down } else { Icon::Chevron }.size(control::SMALL_ICON),
                    ))
                    .child(
                        div()
                            .id(("chat.thought.label", i))
                            .test_support()
                            .flex_none()
                            .min_w(size::thought_label_min())
                            .font_weight(FontWeight::MEDIUM)
                            .child(if streaming { "Thinking…" } else { "Thought" }),
                    )
                    .when(!expanded && !streaming && !preview.is_empty(), |d| {
                        d.child(div().flex_1().min_w_0().truncate().italic().child(preview))
                    });
                let body = if expanded {
                    Some(text.clone())
                } else if streaming {
                    Some(thought_tail(text, 4))
                } else {
                    None
                }
                .filter(|b| !b.trim().is_empty());
                let line_h = theme::scale(px(18.));
                self.row(i, format!("Thinking: {text}"))
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .child(header)
                    .children(body.map(|body| {
                        div()
                            .id(("chat.thought.body", i))
                            .test_support()
                            .aria_label(SharedString::from(body.clone()))
                            .ml(space::MD)
                            .pl(space::SM)
                            .border_l_1()
                            .border_color(t.line)
                            .text_size(text::small())
                            .line_height(line_h)
                            .text_color(t.muted)
                            .italic()
                            .whitespace_normal()
                            .when(!expanded && streaming, |d| {
                                d.max_h(line_h * 4.).overflow_hidden()
                            })
                            .child(body)
                    }))
                    .into_any_element()
            }
            Item::Tool(tool) if tool.status.as_deref() == Some("denied") => {
                let icon = ui::icon_slot(Icon::Close.size(control::SMALL_ICON)).into_any_element();
                let name = kind(tool);
                let output = output(tool);
                let reason = output
                    .lines()
                    .map(str::trim)
                    .find(|s| !s.is_empty())
                    .unwrap_or_default();
                let label = format!("Blocked {name}: {reason}");
                line(label, icon, format!("Blocked {name}"), reason.into()).into_any_element()
            }
            Item::Tool(tool) => {
                let (name, raw_detail, output) = (kind(tool), title(tool), output(tool));
                let file = self.file_of(&name, &raw_detail, tool, cx);
                let line_detail = first_line(raw_detail);
                let checkout = file
                    .as_ref()
                    .map(|loc| loc.repo.as_str())
                    .unwrap_or_else(|| self.session.read(cx).repo.as_str());
                let (full_detail, shown_detail) = if is_command_tool(tool) {
                    (line_detail.clone(), line_detail)
                } else {
                    let full = crate::util::short_text_paths(&line_detail, Some(checkout), None);
                    let shown = if full.chars().count() > 72 {
                        crate::util::short_text_paths(&line_detail, Some(checkout), Some(72))
                    } else {
                        full.clone()
                    };
                    (full, shown)
                };
                let status = self.tool_state(at, tool, cx);
                let label = format!("{name} {full_detail} {}", status.label());
                let shown = self.outputs.contains(&tool.id);
                let key = tool.id.clone();
                let stats = tool.lines.map(|(add, del)| {
                    div()
                        .flex()
                        .flex_none()
                        .gap(space::XS)
                        .font_family(theme::mono(cx))
                        .child(div().text_color(t.success).child(format!("+{add}")))
                        .child(div().text_color(t.error).child(format!("−{del}")))
                });
                let row_focus = file.as_ref().and_then(|_| {
                    ctx.focus
                        .get(&format!("chat.tool.focus.{session:?}.{}", at.1))
                        .cloned()
                });
                let row_focused = row_focus.as_ref().is_some_and(|f| f.is_focused(window));
                let open = file.clone().map(|loc| {
                    ui::quiet_button(("chat.tool.open", i), "Open", cx)
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Open")
                        .flex_none()
                        .h(theme::scale(px(20.)))
                        .px(space::SM)
                        .text_size(text::label())
                        .when(!row_focused, |b| b.invisible())
                        .group_hover(ui::HOVER, |s| s.visible())
                        .on_hint_click(move |_, _, cx| {
                            cx.stop_propagation();
                            kernel::nav::open(cx, loc.clone());
                        })
                });
                let mut head = line(label, status.icon(cx), name, shown_detail)
                    .group(ui::HOVER)
                    .children(stats)
                    .when_some(row_focus.clone(), |d, focus| {
                        d.relative()
                            .track_focus(&focus)
                            .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                if !window.default_prevented() {
                                    window.focus(&focus, cx);
                                }
                            })
                    })
                    .when(!output.is_empty(), |d| {
                        let me = self.me.clone();
                        d.child(ui::icon_slot(
                            if shown { Icon::Down } else { Icon::Chevron }
                                .size(control::SMALL_ICON),
                        ))
                        .cursor_pointer()
                        .role(Role::Button)
                        .hover(|s| s.text_color(t.fg))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_hint_click(move |_, _, cx| {
                            me.update(cx, |this, cx| {
                                if !this.outputs.remove(&key) {
                                    this.outputs.insert(key.clone());
                                }
                                cx.notify();
                            })
                            .ok();
                        })
                    })
                    .children(open);
                if let Some(loc) = file {
                    let abs = ui::menu::checkout_path(&loc.repo, &loc.path);
                    let path = PathBuf::from(&abs);
                    head = head.on_context_menu(move |_| {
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
                let out = (shown && !output.is_empty()).then(|| {
                    div()
                        .id(("chat.output", i))
                        .test_support()
                        .aria_label(SharedString::from(output.clone()))
                        .max_h(px(240.))
                        .overflow_y_scroll()
                        .ml(space::XXL)
                        .px(space::LG)
                        .py(space::MD)
                        .rounded(radius::ITEM)
                        .border_1()
                        .border_color(t.line)
                        .bg(t.code_block_bg)
                        .text_size(theme::doc::code())
                        .line_height(theme::scale(px(20.)))
                        .font_family(theme::mono(cx))
                        .whitespace_normal()
                        .child(output)
                });
                div()
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .child(head)
                    .children(out)
                    .into_any_element()
            }
            Item::End {
                stop,
                ms,
                config,
                record,
            } => self.end(
                i,
                at,
                crate::chat::done(*stop),
                Some(*ms),
                config,
                record.as_deref(),
                cx,
            ),
            Item::PastTurn(config) => self.end(i, at, true, None, config, None, cx),
            Item::Ask {
                id,
                tool,
                answer,
                always,
                questions,
            } => self.ask(
                (i, id),
                tool,
                *answer,
                always.as_deref(),
                questions,
                ctx,
                window,
                cx,
            ),
            Item::Changes { .. } | Item::Docs { .. } => unreachable!(),
            Item::Note(text) => self
                .row(i, text.clone())
                .text_size(text::small())
                .text_color(t.muted)
                .child(text.clone())
                .into_any_element(),
            Item::Error(text) => self
                .row(i, text.clone())
                .text_size(text::small())
                .text_color(t.error)
                .child(text.clone())
                .into_any_element(),
            Item::Attached(chips) => {
                let names: Vec<_> = chips.iter().map(|c| c.name.as_str()).collect();
                let looks: Rc<Vec<_>> = Rc::new(
                    (chips.iter())
                        .filter_map(|c| {
                            Some(QuickLookItem::Loose {
                                name: c.name.clone(),
                                path: c.saved.as_ref()?.display().to_string(),
                            })
                        })
                        .collect(),
                );
                let mut look_index = 0;
                let links: Vec<_> = chips
                    .iter()
                    .enumerate()
                    .map(|(j, c)| {
                        let name = SharedString::from(c.name.clone());
                        let tip = name.clone();
                        match &c.saved {
                            None => div()
                                .id(SharedString::from(format!("chat.attachment.{i}.{j}")))
                                .min_w_0()
                                .max_w_full()
                                .truncate()
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tip.clone()).build(window, cx)
                                })
                                .child(name)
                                .into_any_element(),
                            Some(saved) => {
                                let (k, looks) = (look_index, looks.clone());
                                let menu_looks = looks.clone();
                                look_index += 1;
                                let saved = saved.clone();
                                let saved_str = saved.display().to_string();
                                let att_focus = ctx
                                    .focus
                                    .get(&format!("chat.attachment.focus.{session:?}.{}.{j}", at.1))
                                    .cloned();
                                ui::pressable_shrink(SharedString::from(format!(
                                    "chat.attachment.{}",
                                    c.name
                                )))
                                .test_support()
                                .relative()
                                .when_some(att_focus, |d, f| {
                                    d.track_focus(&f)
                                        .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
                                })
                                .role(Role::Button)
                                .aria_label(name.clone())
                                .max_w_full()
                                .cursor_pointer()
                                .text_color(t.accent)
                                .hover(|s| s.underline())
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tip.clone()).build(window, cx)
                                })
                                .child(div().min_w_0().truncate().child(name))
                                .on_hint_click(move |_, window, cx| {
                                    open_quick_look(looks.to_vec(), k, None, window, cx)
                                })
                                .on_context_menu(move |_| {
                                    let mut menu = ui::Menu::default().item("Quick Look", {
                                        let looks = menu_looks.clone();
                                        move |window, cx| {
                                            open_quick_look(looks.to_vec(), k, None, window, cx)
                                        }
                                    });
                                    if local {
                                        menu = menu.item(
                                            files::REVEAL_LABEL,
                                            files::reveal_menu_item(saved.clone()),
                                        );
                                    }
                                    menu.separator()
                                        .item("Copy Path", ui::menu::copy_path(&saved_str))
                                })
                                .into_any_element()
                            }
                        }
                    })
                    .collect();
                self.row(i, format!("Attached: {}", names.join(", ")))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(space::SM)
                    .gap_y(space::XXS)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(div().flex_none().child("Attached:"))
                    .children(links)
                    .into_any_element()
            }
            Item::Woken => self
                .row(i, "Woken by new messages")
                .text_size(text::small())
                .text_color(t.muted)
                .child("Woken by new messages")
                .into_any_element(),
            Item::Act(act) => {
                let text = match act {
                    Act::Proc(p) => format!(
                        "{:?} the process {} in {}",
                        p.op,
                        p.name,
                        p.repo.as_deref().unwrap_or_default()
                    ),
                    Act::Define(d) => format!(
                        "Defined the process {} in {}",
                        d.name,
                        d.repo.as_deref().unwrap_or_default()
                    ),
                    Act::Gate(g) => format!("Checked {}", g.repo.as_deref().unwrap_or_default()),
                    Act::Work(work) => {
                        format!(
                            "Started a worker in {}",
                            work.repo.as_deref().unwrap_or_default()
                        )
                    }
                    Act::Loop(plan) => format!("Started a plan loop on {}", plan.branch),
                    Act::Track(_) => "Updated the task list".into(),
                    Act::Name(n) => format!("Named the mission {}", n.name),
                    Act::Title(t) => format!("Titled the chat {}", t.title),
                    Act::Jira(j) | Act::Tracker(j) => match j {
                        detached_core::host::JiraAct::Transition { key, to } => {
                            format!("Moved {key} to {to}")
                        }
                        detached_core::host::JiraAct::Comment { key, .. } => {
                            format!("Commented on {key}")
                        }
                        detached_core::host::JiraAct::Assign { key, assignee } => match assignee {
                            detached_core::jira::Assignee::Me => format!("Assigned {key} to me"),
                            detached_core::jira::Assignee::None => format!("Unassigned {key}"),
                        },
                        detached_core::host::JiraAct::Create {
                            project,
                            issue_type,
                            summary,
                            ..
                        } => format!("Created {issue_type} in {project}: {summary}"),
                    },
                    Act::ReportStep(report) => {
                        format!("Reported step at {}\n{}", report.sha, report.summary)
                    }
                    Act::Send(m) => format!("To {}: {}", crate::chat::name_of(&m.to, cx), m.text),
                    Act::Watch(w) => match &w.process {
                        Some(p) => format!(
                            "Watching the process {p} in {}",
                            w.repo.as_deref().unwrap_or_default()
                        ),
                        None => format!(
                            "Watching the pipeline in {}",
                            w.repo.as_deref().unwrap_or_default()
                        ),
                    },
                    Act::Forge(f) => {
                        let target = if let Some(mr) = f.mr {
                            format!(" MR #{mr}")
                        } else if let Some(issue) = f.issue {
                            format!(" issue #{issue}")
                        } else if let Some(job) = f.job {
                            format!(" job #{job}")
                        } else if let Some(pipeline) = f.pipeline {
                            format!(" pipeline #{pipeline}")
                        } else {
                            String::new()
                        };
                        format!(
                            "Forge {}{target} in {}",
                            f.op.as_str(),
                            f.repo.as_deref().unwrap_or_default()
                        )
                    }
                    act => format!("{act:?}"),
                };
                self.row(i, text.clone())
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(text)
                    .into_any_element()
            }
        }
    }

    /// The file a file tool worked on, resolved across all repos in the session.
    pub(in crate::chat::view) fn file_of(
        &self,
        name: &str,
        detail: &str,
        tool: &Tool,
        cx: &App,
    ) -> Option<Location> {
        let chat = self.session.read(cx);
        if (chat.is_mirror() && !crate::chat::connected(chat, cx))
            || !matches!(
                name,
                "Read" | "Edit" | "MultiEdit" | "Write" | "NotebookEdit"
            )
        {
            return None;
        }
        let (raw, allow_relative) = match tool.input.as_ref() {
            Some(v) => {
                if let Some(p) = [
                    "file_path",
                    "notebook_path",
                    "Path",
                    "path",
                    "TargetFile",
                    "AbsolutePath",
                ]
                .into_iter()
                .find_map(|k| v[k].as_str().filter(|s| !s.is_empty()))
                {
                    (p, true)
                } else if let Some(changes) = v.as_array().or_else(|| v["changes"].as_array()) {
                    let [only] = changes.as_slice() else {
                        return None;
                    };
                    (only["path"].as_str().filter(|s| !s.is_empty())?, true)
                } else {
                    (detail, false)
                }
            }
            None => (detail, false),
        };
        if raw.is_empty() {
            return None;
        }
        let repos = chat_repos(chat, cx);
        resolve_file(&repos, &chat.repo, raw, allow_relative)
    }
}

fn chat_repos(chat: &Chat, cx: &App) -> Vec<String> {
    let mut repos = Vec::new();
    let mut push = |p: String| {
        if !repos.iter().any(|r| r == &p) {
            repos.push(p);
        }
    };
    for r in &chat.checkouts {
        push(r.path.clone());
    }
    if let Some(s) = chat.current() {
        for r in s.read(cx).repos(cx) {
            push(r);
        }
    }
    let w = Workspace::get(cx);
    if w.scope().id() == chat.scope()
        && chat
            .owner()
            .is_none_or(|(ws, id)| w.id() == Some(ws) && w.session_id() == id)
    {
        for r in w.session_repos() {
            push(r.path.clone());
        }
    }
    push(chat.repo.clone());
    repos
}

pub(in crate::chat::view) fn chat_scoped_repos(chat: &Chat, cx: &App) -> Vec<String> {
    let mut all = Vec::new();
    let mut push = |p: String| {
        if !all.iter().any(|r| r == &p) {
            all.push(p);
        }
    };
    let w = Workspace::get(cx);
    let live = w.scope().id() == chat.scope()
        && chat
            .owner()
            .is_none_or(|(ws, id)| w.id() == Some(ws) && w.session_id() == id);
    if live {
        for r in w.session_repos() {
            push(r.path.clone());
        }
    } else if let Some(s) = chat.current() {
        let repos = s.read(cx).repos(cx);
        return if repos.is_empty() {
            vec![chat.repo.clone()]
        } else {
            repos
        };
    } else {
        for r in &chat.checkouts {
            push(r.path.clone());
        }
    }
    drop(push);
    let session_chat = chat.all_repos
        || chat.current().map_or_else(
            || {
                chat.owner().is_some_and(|(ws, id)| {
                    id != detached_core::sessions::MAIN
                        && (detached_core::sessions::chat_owner(kernel::core(cx), &chat.repo)
                            == Some((ws, id))
                            || (chat.is_mirror() && !all.iter().any(|r| r == &chat.repo)))
                })
            },
            |s| {
                let spec = &s.read(cx).spec;
                spec.session_chat || !spec.session_repos.is_empty()
            },
        );
    if session_chat {
        return if all.is_empty() {
            vec![chat.repo.clone()]
        } else {
            all
        };
    }
    if all.iter().any(|r| r == &chat.repo) {
        return vec![chat.repo.clone()];
    }
    let folder = Path::new(&chat.repo);
    let inside: Vec<String> = all
        .into_iter()
        .filter(|r| Path::new(r).starts_with(folder))
        .collect();
    if inside.is_empty() {
        vec![chat.repo.clone()]
    } else {
        inside
    }
}
