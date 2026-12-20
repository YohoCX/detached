//! Session and member rows for the left rail.

use detached_core::sessions::{MAIN, MemberState, Stage, Workset};
use detached_core::types::{InProgress, RepoStatus};
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, Div, ElementId, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Role, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, transparent_black,
};
use kernel::doc::Doc;
use kernel::repo::Repo;
use kernel::workspace::Workspace;

use super::{LeftData, SessionFocus};
use crate::shell::{self, data};
use crate::{actions, chat, sessions, util};
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::theme::{control, mono, rail, segment};
use ui::{self, Icon, Signal, radius, space, text, theme};

struct RowMeta<'a> {
    id: &'a str,
    name: &'a str,
    expanded: bool,
    selected: bool,
    narrow: bool,
    editable: bool,
}

pub(super) fn session_row(
    set: Option<&Workset>,
    selected_session: Option<&str>,
    selected_chat: Option<&Doc>,
    expanded_ids: &[String],
    d: &LeftData<'_>,
    focused_summary: &mut Option<(String, Vec<String>)>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let (id, name) = set.map_or((MAIN, "Main checkouts"), |set| {
        (set.id.as_str(), set.name.as_str())
    });
    let focus = &d.row_focus[id];
    let chats = visible_chats(Workspace::get(cx).scope().id(), id, cx);
    let meta = data::session_signal(cx, set);
    let badge = [
        chat::State::Waiting,
        chat::State::Failed,
        chat::State::Working,
        chat::State::Done,
    ]
    .into_iter()
    .find(|state| chats.iter().any(|c| c.state(cx) == *state));
    let expanded = expanded_ids.iter().any(|open| open == id);
    let active_chat = |c: &chat::SessionChat| {
        selected_session == Some(id)
            && !c.past_only
            && matches!(selected_chat, Some(Doc::Chat { repo, n }) if repo == &c.tab.repo && *n == c.tab.n)
    };
    let selected = selected_session == Some(id) && !(expanded && chats.iter().any(active_chat));
    let earlier = chats.iter().filter(|c| c.past_only && !c.conductor).count();
    let has_chats = !chats.is_empty();
    let chat_rows = chats
        .into_iter()
        .filter(|c| !c.past_only || c.conductor)
        .map(|c| {
            let active = active_chat(&c);
            chat_row(id, c, active, cx)
        });
    let members = if expanded {
        expanded_members(set, id, cx)
    } else {
        vec![]
    };

    let tasks = set.and_then(|set| kernel::workset::tasks::progress(cx, &set.id));
    let summary = [
        tasks.map(|(done, total)| format!("Tasks: {done} of {total} complete")),
        badge.map(|state| format!("Chat: {state:?}")),
        Some(format!("Repository: {}", meta.repository_detail)),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    let detail = summary.join("\n");
    if d.narrow && d.keyboard_row == Some(id) {
        *focused_summary = Some((id.to_owned(), summary));
    }

    let row_meta = RowMeta {
        id,
        name,
        expanded,
        selected,
        narrow: d.narrow,
        editable: set.is_some(),
    };
    let slot = row_slot(&row_meta, &meta, badge, tasks, focus, cx);
    let pressable = row_pressable(&row_meta, set, detail, focus, cx);
    let row = row_layout(&row_meta, pressable, meta, slot, cx);

    div()
        .flex()
        .flex_col()
        .flex_none()
        .rounded(radius::ITEM)
        .border_1()
        .border_color(if selected {
            t.selected_ring
        } else {
            transparent_black()
        })
        .child(row)
        .when(expanded && (has_chats || !members.is_empty()), |d| {
            d.child(expanded_children(id, members, chat_rows, earlier, cx))
        })
        .into_any_element()
}

fn visible_chats(scope: &kernel::calls::ScopeId, id: &str, cx: &App) -> Vec<chat::SessionChat> {
    let mut chats = chat::chats_of(scope, id, cx);
    let reports = chat::worker_reports(scope, &chats, cx);
    chats.retain(|c| {
        c.worker.is_none()
            && !reports.contains_key(&c.key(cx))
            && (c.conductor || !c.tab.chat.as_ref().is_some_and(|m| m.read(cx).is_new(cx)))
    });
    chats
}

fn expanded_children(
    id: &str,
    members: Vec<AnyElement>,
    chat_rows: impl IntoIterator<Item = AnyElement>,
    earlier: usize,
    cx: &App,
) -> Div {
    let history_id = id.to_owned();
    div()
        .flex()
        .flex_col()
        .pb(space::XS)
        .children(members)
        .children(chat_rows)
        .when(earlier > 0, |d| {
            let label = format!("Chat history ({earlier})");
            d.child(
                ui::quiet_button(
                    SharedString::from(format!("sessions.earlier.{history_id}")),
                    label.clone(),
                    cx,
                )
                .test_support()
                .role(Role::Button)
                .aria_label(label)
                .tab_index(0)
                .on_hint_click(move |_, _, cx| crate::search::session_chats(&history_id, cx)),
            )
        })
}

fn chat_row(id: &str, c: chat::SessionChat, active: bool, cx: &App) -> AnyElement {
    let t = theme(cx);
    let state = c.state(cx);
    let title = c.title(cx);
    let row_id = if c.past_only {
        format!("sessions.chat.{id}.{}", c.key(cx))
    } else {
        format!("sessions.chat.{id}.{}.{}", c.tab.repo, c.tab.n)
    };
    let desc = if c.conductor {
        format!("Conductor · {state:?} · {}", c.tab.place)
    } else {
        format!("{state:?} · {}", c.tab.place)
    };
    let tip = if c.conductor {
        format!("Conductor · {title}\n{state:?} · {}", c.tab.place)
    } else {
        format!("{title}\n{state:?} · {}", c.tab.place)
    };
    let conductor_icon = c.conductor.then(|| {
        div()
            .id(SharedString::from(format!("{row_id}.conductor")))
            .test_support()
            .aria_label("Conductor")
            .flex_none()
            .text_color(t.muted)
            .child(Icon::Conductor.size(control::SMALL_ICON))
    });
    let context = c.clone();
    ui::pressable(SharedString::from(row_id))
        .test_support()
        .tab_index(0)
        .role(Role::ListItem)
        .aria_label(title.clone())
        .aria_description(desc)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .aria_selected(active)
        .gap(space::SM)
        .pl(space::XL)
        .pr(space::MD)
        .py(space::XS)
        .rounded(radius::ITEM)
        .text_size(text::small())
        .when(active, |d| d.bg(t.active_bg).shadow(vec![ui::marker(cx)]))
        .hover(|d| d.bg(t.hover))
        .focus_visible(|d| d.bg(t.hover).shadow(vec![ui::marker(cx)]))
        .child(chat::state_icon(state, cx))
        .children(conductor_icon)
        .child(div().min_w_0().truncate().child(title))
        .on_context_menu(move |cx| context.menu(cx))
        .on_hint_click(move |_, w, cx| {
            shell::enter_session(w, cx);
            c.open(cx);
        })
        .into_any_element()
}

fn expanded_members(set: Option<&Workset>, id: &str, cx: &App) -> Vec<AnyElement> {
    let w = Workspace::get(cx);
    let status = |path: &str| Repo::get(cx, path).and_then(Repo::status);
    let needs_look = |path: &str, state: MemberState| {
        state != MemberState::Ready || status(path).is_some_and(|s| s.in_progress.is_some())
    };
    let branch = set.and_then(sessions::shared_branch);
    if let Some(set) = set {
        set.members
            .iter()
            .filter(|m| needs_look(&m.path, m.state))
            .map(|m| {
                let info = w.name_of(&m.repo);
                let mname = if info == m.repo {
                    util::folder_name(info)
                } else {
                    info
                };
                member_row(
                    mname.to_owned(),
                    &m.path,
                    m.state,
                    Some((id, &m.repo)),
                    branch,
                    cx,
                )
            })
            .collect()
    } else {
        w.repos()
            .iter()
            .filter(|r| r.worktree_of.is_none())
            .filter(|r| needs_look(&r.path, MemberState::Ready))
            .map(|r| member_row(r.name.clone(), &r.path, MemberState::Ready, None, None, cx))
            .collect()
    }
}

fn open_new_chat(id: &str, window: &mut Window, cx: &mut App) {
    sessions::select(id, window, cx);
    if Workspace::get(cx).session_id() == id {
        chat::new_session_chat(cx);
    }
}

fn rename_session(id: &str, window: &mut Window, cx: &mut App) {
    sessions::select(id, window, cx);
    actions::dispatch(window, cx, "session.rename");
}

fn hover_button(
    button_id: String,
    icon: Icon,
    title: String,
    handle: &FocusHandle,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    ui::titled(
        ui::icon_button(
            SharedString::from(button_id),
            icon.size(control::SMALL_ICON),
            cx,
        )
        .h_auto()
        .min_w_0()
        .p(space::XS),
        title,
    )
    .test_support()
    .track_focus(handle)
    .opacity(0.)
    .group_hover(ui::HOVER, |s| s.opacity(1.))
    .focus(|s| s.opacity(1.))
    .on_key_down(|e, _, cx| {
        // Overview handles the same keys while the button waits for key-up.
        if !e.keystroke.modifiers.modified()
            && matches!(e.keystroke.key.as_str(), "enter" | "space")
        {
            cx.stop_propagation();
        }
    })
}

fn trailing_meta(
    id: &str,
    meta: &data::SessionRowMeta,
    narrow: bool,
    cx: &App,
) -> Option<AnyElement> {
    let t = theme(cx);
    let sub_right_color = match meta.sub_right_signal {
        Some(Signal::Wait) => t.wait,
        Some(Signal::Ready) => t.ready,
        Some(Signal::Fail) => t.fail,
        _ => t.muted,
    };
    let sub_right_text: SharedString = if narrow {
        match meta.sub_right.as_str() {
            "Status unavailable" => "Unavailable".into(),
            "Loading status…" => "Loading…".into(),
            "Host offline" => "Offline".into(),
            _ => meta.sub_right.clone().into(),
        }
    } else {
        meta.sub_right.clone().into()
    };
    let sub_right_max = if narrow {
        rail::SUB_RIGHT_NARROW_MAX
    } else {
        rail::sub_right_max()
    };

    if meta.changed > 0 && meta.sub_right_signal.is_none() {
        let s = if meta.changed == 1 { "" } else { "s" };
        Some(
            div()
                .id(SharedString::from(format!("sessions.row.{id}.changed")))
                .test_support()
                .aria_label(SharedString::from(format!(
                    "{} changed file{s}",
                    meta.changed
                )))
                .min_w_0()
                .max_w(sub_right_max)
                .truncate()
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(sub_right_color)
                .child(sub_right_text)
                .into_any_element(),
        )
    } else if meta.active {
        Some(
            div()
                .min_w_0()
                .max_w(sub_right_max)
                .truncate()
                .font_family(mono(cx))
                .text_color(sub_right_color)
                .child(sub_right_text)
                .into_any_element(),
        )
    } else if meta.sub_right_signal == Some(Signal::Ready) {
        Some(
            div()
                .flex_none()
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(t.ready)
                .child("Ready")
                .into_any_element(),
        )
    } else {
        None
    }
}

fn row_slot(
    row: &RowMeta<'_>,
    meta: &data::SessionRowMeta,
    badge: Option<chat::State>,
    tasks: Option<(usize, usize)>,
    focus: &SessionFocus,
    cx: &App,
) -> Div {
    let t = theme(cx);
    let chat_id = row.id.to_owned();
    let chat_button = hover_button(
        format!("sessions.newChat.{}", row.id),
        Icon::Chat,
        format!("New chat in {}", row.name),
        &focus.chat,
        cx,
    )
    .on_hint_click(move |_, window, cx| {
        cx.stop_propagation();
        open_new_chat(&chat_id, window, cx);
    });
    let rename_id = row.id.to_owned();
    let rename_button = row.editable.then(|| {
        hover_button(
            format!("sessions.rename.{}", row.id),
            Icon::Edit,
            "Rename session".into(),
            &focus.rename,
            cx,
        )
        .on_hint_click(move |_, window, cx| {
            rename_session(&rename_id, window, cx);
            cx.stop_propagation();
        })
    });
    let badge_el = badge.map(|state| {
        div()
            .id(SharedString::from(format!("sessions.row.{}.state", row.id)))
            .test_support()
            .aria_label(SharedString::from(format!("{state:?}")))
            .child(chat::state_icon(state, cx))
    });
    let progress = tasks.filter(|_| !row.narrow).map(|(done, total)| {
        let label = format!("{done}/{total}");
        let summary = format!("Tasks: {done} of {total} complete");
        div()
            .id(SharedString::from(format!("sessions.row.{}.tasks", row.id)))
            .test_support()
            .aria_label(summary.clone())
            .tooltip(move |window, cx| Tooltip::new(summary.clone()).build(window, cx))
            .flex_none()
            .font_family(mono(cx))
            .text_size(text::label())
            .text_color(t.muted)
            .child(label)
    });
    let trailing_right = trailing_meta(row.id, meta, row.narrow, cx);
    ui::hover_slot_tabbable(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::SM)
            .children(progress)
            .children(badge_el)
            .children(trailing_right),
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::XXS)
            .children(rename_button)
            .child(chat_button),
        if row.selected {
            t.active_bg
        } else {
            t.panel_bg.blend(t.hover)
        },
        focus.action_focused,
    )
}

fn session_menu(id: String, set: Option<Workset>, has_repos: bool) -> ui::Menu {
    let chat_id = id.clone();
    let repo_id = id.clone();
    let mut menu = ui::Menu::default().item("New chat", move |window, cx| {
        open_new_chat(&chat_id, window, cx);
    });
    if has_repos {
        menu = menu.item("New chat in a repo…", move |window, cx| {
            sessions::select(&repo_id, window, cx);
            if Workspace::get(cx).session_id() == repo_id {
                chat::choose_repo_chat(window, cx);
            }
        });
    }
    if let Some(set) = set {
        let add = set.id.clone();
        let archive = set.id.clone();
        let cleanup = set.clone();
        menu = menu
            .separator()
            .item("Rename…", move |window, cx| {
                rename_session(&id, window, cx);
            })
            .item("Add repository…", move |window, cx| {
                sessions::select(&add, window, cx);
                sessions::provision::add(window, cx);
            })
            .item("Archive…", move |window, cx| {
                sessions::select(&archive, window, cx);
                sessions::provision::archive(window, cx);
            });
        if set.members.iter().any(|member| member.claims_path()) {
            menu = menu.item("Remove worktrees…", move |window, cx| {
                sessions::provision::cleanup(cleanup.clone(), window, cx)
            });
        }
        if set
            .members
            .iter()
            .any(|m| !m.state.usable() || m.stage != Stage::Ready)
        {
            let missing: Vec<_> = set
                .members
                .iter()
                .filter(|m| !m.state.usable())
                .map(|m| m.repo.clone())
                .collect();
            if !missing.is_empty() {
                let drop_id = set.id.clone();
                menu = menu.item("Drop from session", move |_, cx| {
                    sessions::provision::drop_members_now(drop_id.clone(), missing.clone(), cx);
                });
            }
            menu = menu.item("Provisioning details…", move |window, cx| {
                sessions::provision::recover(set.clone(), window, cx)
            });
        }
    }
    menu
}

fn row_pressable(
    row: &RowMeta<'_>,
    set: Option<&Workset>,
    detail: String,
    focus: &SessionFocus,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let t = theme(cx);
    let w = Workspace::get(cx);
    let has_repos = set.map_or_else(
        || w.repos().iter().any(|r| r.worktree_of.is_none()),
        |s| s.members.iter().any(|m| m.state.usable()),
    );
    let click_id = row.id.to_owned();
    let menu_id = row.id.to_owned();
    let operations = set.cloned();
    let row_focus = focus.row.clone();

    ui::pressable(SharedString::from(format!("sessions.row.{}", row.id)))
        .test_support()
        .track_focus(&focus.row)
        .group(ui::HOVER)
        .relative()
        .role(Role::ListItem)
        .aria_label(row.name.to_owned())
        .aria_description(detail.clone())
        .tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx))
        .aria_selected(row.selected)
        .rounded(radius::ITEM)
        .when(row.selected, |d| d.bg(t.active_bg))
        .when(!row.selected, |d| d.hover(|d| d.bg(t.hover)))
        .focus_visible(|d| d.bg(t.hover).shadow(vec![ui::marker(cx)]))
        .on_key_down(move |e, window, cx| {
            if row_focus.is_focused(window)
                && !e.keystroke.modifiers.modified()
                && matches!(e.keystroke.key.as_str(), "enter" | "space")
            {
                cx.stop_propagation();
            }
        })
        .on_hint_click(move |_, window, cx| sessions::select_from_rail(&click_id, window, cx))
        .when(set.is_none(), |d| d.child(ui::anchor("sessions.row.main")))
        .on_context_menu(move |_| session_menu(menu_id.clone(), operations.clone(), has_repos))
}

fn row_layout(
    row: &RowMeta<'_>,
    pressable: ObservedElement<Stateful<Div>>,
    meta: data::SessionRowMeta,
    slot: Div,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let t = theme(cx);
    let toggle_id = row.id.to_owned();
    let expanded = row.expanded;
    let leading: AnyElement = if row.editable {
        ui::signal_dot(meta.signal, cx).into_any_element()
    } else {
        div()
            .text_color(t.muted)
            .child(Icon::Home.size(control::ICON))
            .into_any_element()
    };
    let expand_btn = ui::pressable(SharedString::from(format!("sessions.expand.{}", row.id)))
        .test_support()
        .role(Role::Button)
        .aria_label(format!("Expand or collapse {}", row.name))
        .aria_expanded(expanded)
        .child(ui::tree::chevron(expanded))
        .on_hint_click(move |_, window, cx| {
            sessions::set_expanded(&toggle_id, !expanded, cx);
            window.refresh();
            cx.stop_propagation();
        });
    let title_el = div()
        .id(SharedString::from(format!("sessions.row.{}.title", row.id)))
        .test_support()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(text::body())
        .font_weight(if row.selected {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .child(row.name.to_owned());

    if meta.active {
        pressable
            .flex_col()
            .items_start()
            .gap(space::XXS)
            .px(space::MD)
            .py(space::SM)
            .child(
                div()
                    .flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(space::SM)
                    .child(expand_btn)
                    .child(leading)
                    .child(title_el),
            )
            .child(
                div()
                    .flex()
                    .w_full()
                    .min_w_0()
                    .min_h(rail::meta_row())
                    .items_center()
                    .justify_between()
                    .gap(space::SM)
                    .pl(space::LG)
                    .text_size(text::label())
                    .text_color(t.muted)
                    .font_family(mono(cx))
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "sessions.row.{}.subLeft",
                                row.id
                            )))
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(meta.sub_left),
                    )
                    .child(slot),
            )
    } else {
        pressable
            .w_full()
            .min_w_0()
            .h(rail::row())
            .gap(space::SM)
            .px(space::MD)
            .child(expand_btn)
            .child(leading)
            .child(title_el)
            .child(slot.h_full())
    }
}

fn member_row(
    name: String,
    path: &str,
    state: MemberState,
    member: Option<(&str, &str)>,
    shared_branch: Option<&str>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let status = Repo::get(cx, path).and_then(Repo::status);
    let branch = status
        .and_then(|s| s.branch.clone())
        .filter(|branch| Some(branch.as_str()) != shared_branch);
    let sync = status.map(sync_label).unwrap_or_default();
    let changed = status.map_or(0, |s| s.changes.len());
    let detail = match state {
        MemberState::Ready => status.and_then(|s| s.in_progress.as_ref()).map(operation),
        state if state.is_gone() => Some("Worktree removed"),
        state => Some(state.label()),
    };
    let project_repo = member.map(|(_, repo)| repo).unwrap_or(path).to_owned();
    let member_owned = member.map(|(s, r)| (s.to_owned(), r.to_owned()));
    div()
        .id(SharedString::from(format!("sessions.member.{path}")))
        .when(member.is_some(), |d| {
            d.tab_index(0)
                .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
        })
        .on_context_menu(move |_| {
            let open_repo = project_repo.clone();
            let menu = ui::Menu::default().item("Project settings…", move |_, cx| {
                crate::settings::open_project(cx, open_repo.clone());
            });
            let Some((session, repo)) = member_owned.clone() else {
                return menu;
            };
            if state.usable() {
                menu.separator()
                    .item("Remove from session…", move |window, cx| {
                        sessions::select(&session, window, cx);
                        sessions::provision::remove_member(repo.clone(), window, cx);
                    })
            } else {
                let archive_id = session.clone();
                menu.separator()
                    .item("Drop from session", move |_, cx| {
                        sessions::provision::drop_members_now(
                            session.clone(),
                            vec![repo.clone()],
                            cx,
                        );
                    })
                    .item("Archive session", move |_, cx| {
                        sessions::provision::archive_now(archive_id.clone(), cx);
                    })
            }
        })
        .test_support()
        .role(Role::ListItem)
        .aria_label(name.clone())
        .flex()
        .items_center()
        .gap(space::XS)
        .h(segment::height())
        .pl(space::XL)
        .pr(space::MD)
        .text_size(text::small())
        .text_color(t.fg)
        .child(div().min_w_0().truncate().child(name))
        .when_some(branch, |d, branch| {
            d.child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(branch),
            )
        })
        .child(div().flex_1())
        .when(!sync.is_empty(), |d| {
            d.child(
                div()
                    .flex_none()
                    .font_family(mono(cx))
                    .text_color(t.muted)
                    .child(sync),
            )
        })
        .when(changed > 0, |d| {
            d.child(
                div()
                    .id(ElementId::Name("changed".into()))
                    .flex_none()
                    .font_family(mono(cx))
                    .text_color(t.muted)
                    .child(format!("●{changed}")),
            )
        })
        .when_some(detail, |d, detail| {
            d.child(
                div()
                    .flex_none()
                    .text_size(text::letter())
                    .text_color(t.wait)
                    .child(detail),
            )
        })
        .into_any_element()
}

fn sync_label(status: &RepoStatus) -> String {
    [("↑", status.ahead), ("↓", status.behind)]
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(arrow, n)| format!("{arrow}{n}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn operation(op: &InProgress) -> &'static str {
    match op {
        InProgress::Merge => "MERGING",
        InProgress::Rebase => "REBASING",
        InProgress::CherryPick => "CHERRY-PICKING",
        InProgress::Revert => "REVERTING",
        InProgress::Bisect => "BISECTING",
    }
}
