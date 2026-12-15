mod activity;
mod changes;
mod chats;
mod checkouts;
mod overlaps;
mod room;
mod screens;
mod status;
mod tasks;

pub(super) use screens::{toggle_changes, toggle_checks, toggle_preview, toggle_processes};

use std::collections::HashSet;

use detached_core::sessions::{MAIN, MemberState, Overlap, Workset};
use detached_core::types::{FileChange, PipelineStatus, RepoStatus};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, EntityId, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, prelude::FluentBuilder,
};
use kernel::{
    activity::Activity, doc::Doc, proc as procs, repo::Repo, resource::Interest,
    session::PromptState, waiting::Waiting, workset, workspace::Workspace,
};

use crate::dock::{self, DocKind};
use crate::files::{DiffDoc, Side, show_diff};
use crate::repos::status::CheckoutStatus;
use crate::{actions, chat, search, shell, util};
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::theme::{mono, room as room_size, segment};
use ui::{self, GAP, Signal, radius, space, text, theme};

use activity::OverviewActivity;

pub(super) struct OverviewDoc;

pub(crate) fn open_review(session: &str, window: &mut Window, cx: &mut App) {
    super::select(session, window, cx);
    let w = Workspace::get(cx);
    if w.id().is_some() && w.session_id() == session {
        dock::open_doc(Doc::SessionOverview, true, window, cx);
        screens::open_changes(window, cx);
        cx.refresh_windows();
    }
}

impl DocKind for OverviewDoc {
    fn view(&self, _: &mut Doc, _: bool, _: &mut Window, cx: &mut App) -> AnyView {
        cx.new(|cx| Overview {
            toggled: HashSet::new(),
            clean_expanded: false,
            checkout_compact: false,
            named: None,
            _workspace: Workspace::observe(cx, |this: &mut Overview, cx| {
                let ws = Workspace::get(cx);
                if this
                    .named
                    .as_ref()
                    .is_some_and(|n| ws.session_id() != n.session || ws.scope().id() != &n.scope)
                {
                    this.named = None;
                }
                cx.notify();
            }),
            _activity: cx.observe(&Activity::global(cx), |_, _, cx| cx.notify()),
            _waiting: cx.observe(&Waiting::global(cx), |_, _, cx| cx.notify()),
        })
        .into()
    }

    fn id(&self, _: &Doc) -> SharedString {
        "doc.session-overview".into()
    }

    fn category(&self, _: &Doc) -> &'static str {
        "code"
    }

    fn title(&self, _: &Doc, _: Option<&AnyView>, cx: &App) -> SharedString {
        if Workspace::get(cx).session_id() == MAIN {
            "Checkouts".into()
        } else {
            "Session room".into()
        }
    }
}

struct Overview {
    clean_expanded: bool,
    checkout_compact: bool,
    toggled: HashSet<String>,
    named: Option<NamedOverview>,
    _workspace: Subscription,
    _activity: Subscription,
    _waiting: Subscription,
}

struct NamedOverview {
    scope: kernel::calls::ScopeId,
    session: String,
    expanded_turns: HashSet<(EntityId, (usize, usize))>,
    expanded_chats: HashSet<EntityId>,
    prompt: Entity<InputState>,
    quick_prompt: Option<(String, String, Task<()>)>,
    _prompt_sub: Subscription,
    tasks: Entity<tasks::TaskList>,
    activity: OverviewActivity,
    overlaps: Option<Interest<Vec<Overlap>>>,
    overlaps_open: bool,
    overlap_files: HashSet<(String, String)>,
}

impl NamedOverview {
    fn new(window: &mut Window, cx: &mut Context<Overview>) -> Self {
        let prompt = cx.new(|cx| InputState::new(window, cx).placeholder("Message session chat…"));
        let _prompt_sub = cx.subscribe_in(&prompt, window, |this, _, e: &InputEvent, w, cx| {
            if matches!(e, InputEvent::PressEnter { .. }) {
                this.send_quick_prompt(w, cx);
            }
        });
        let ws = Workspace::get(cx);
        Self {
            scope: ws.scope().id().clone(),
            session: ws.session_id().to_string(),
            expanded_turns: HashSet::new(),
            expanded_chats: HashSet::new(),
            prompt,
            quick_prompt: None,
            _prompt_sub,
            tasks: cx.new(|cx| tasks::TaskList::new(window, cx)),
            activity: OverviewActivity::new(cx),
            overlaps: None,
            overlaps_open: false,
            overlap_files: HashSet::new(),
        }
    }
}

impl Render for Overview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if Workspace::get(cx).session_id() == MAIN {
            let body = self.checkouts(cx);
            div()
                .id("session.overview")
                .test_support()
                .size_full()
                .min_w_0()
                .overflow_y_scroll()
                .text_size(text::heading())
                .p(GAP * 2.)
                .child(body)
        } else {
            let body = self.session(window, cx);
            div()
                .id("session.overview")
                .test_support()
                .flex()
                .flex_col()
                .size_full()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(body)
        }
    }
}

impl Overview {
    pub(super) fn toggle_turn_files(
        &mut self,
        key: (EntityId, (usize, usize)),
        cx: &mut Context<Self>,
    ) {
        if let Some(named) = self.named.as_mut() {
            if !named.expanded_turns.remove(&key) {
                named.expanded_turns.insert(key);
            }
            cx.notify();
        }
    }

    fn send_quick_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(named) = self.named.as_mut() else {
            return;
        };
        let text = named.prompt.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        if !named.scope.is_local() {
            let w = Workspace::get(cx);
            let scope = w.scope();
            if scope.id() != &named.scope
                || !scope.is_connected()
                || named
                    .quick_prompt
                    .as_ref()
                    .is_some_and(|(_, _, task)| !task.is_ready())
            {
                return;
            }
            let run = chat::session_primary(cx).map(|(_, _, chat)| chat);
            let receipt = named
                .quick_prompt
                .as_ref()
                .filter(|(sent, _, _)| sent == &text)
                .map_or_else(detached_core::backend::random, |(_, id, _)| id.clone());
            let job = chat::send_to_host_session(
                scope.clone(),
                named.session.clone(),
                run,
                receipt.clone(),
                text.clone(),
                cx,
            );
            let sent = text.clone();
            let input = named.prompt.clone();
            let task = cx.spawn_in(window, async move |this, cx| {
                let result = job.await;
                this.update_in(cx, |this, window, cx| {
                    if let Some(named) = this.named.as_mut().filter(|n| n.prompt == input) {
                        match result {
                            Ok((chat, PromptState::Sent)) => {
                                named.quick_prompt = None;
                                if input.read(cx).value().trim() == sent {
                                    input.update(cx, |i, cx| i.set_value("", window, cx));
                                }
                                chat::show_chat(&chat, cx);
                            }
                            Ok((_, PromptState::Unconfirmed)) => {
                                named.quick_prompt = None;
                                chat::say("The host could not confirm prompt delivery", cx);
                            }
                            Ok(_) => {
                                named.quick_prompt = None;
                                chat::say("The host returned the prompt", cx);
                            }
                            Err(e) => chat::say(e, cx),
                        }
                        cx.notify();
                    }
                })
                .ok();
            });
            named.quick_prompt = Some((text, receipt, task));
            return;
        }
        named
            .prompt
            .update(cx, |input, cx| input.set_value("", window, cx));
        if let Some((.., chat_entity)) = chat::ensure_session_chat(cx) {
            chat_entity.update(cx, |c, cx| c.send(text, cx));
            chat::show_chat(&chat_entity, cx);
        }
    }

    fn session(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.named.is_none() {
            self.named = Some(NamedOverview::new(window, cx));
        }
        let repos = Workspace::get(cx).session_repos().to_vec();
        let has_repos = !repos.is_empty();

        let (mut waiting, running, statuses) = {
            let named = self.named.as_mut().expect("named overview");
            if has_repos {
                named.overlaps.get_or_insert_with(|| {
                    Interest::view(workset::overlaps(cx, &named.session), cx)
                });
            } else {
                named.overlaps = None;
            }
            named.activity.rows(cx)
        };

        let w = Workspace::get(cx);
        if let Some(set) = w.sessions().iter().find(|s| s.id == w.session_id())
            && let Some(row) = worktree_problems(set, cx)
        {
            waiting.push(row);
        }
        let clean = has_repos
            && repos.iter().all(|r| {
                CheckoutStatus::read(&r.path, cx)
                    .checked()
                    .is_some_and(|s| s.changes.is_empty() && s.in_progress.is_none())
            });
        let start = clean && waiting.is_empty() && running.is_empty();

        let turns = room::session_turns(cx);
        let group = room::session_group(cx);
        let named = self.named.as_ref().expect("named overview");
        let commits = room::session_commits(&repos, named.activity.monitors(), cx);
        let findings_count =
            room::session_council_finding_count(&repos, named.activity.monitors(), cx);

        let mut changed_count = 0usize;
        let mut docs_count = 0usize;
        let mut running_procs = 0usize;
        let mut ci_failed = false;
        let mut ci_running = false;
        let mut ci_passed = false;
        let scope_id = w.scope().id();
        for r in &repos {
            if let Some(st) = Repo::get(cx, &r.path).and_then(Repo::status) {
                changed_count += st.changes.len();
                docs_count += st
                    .changes
                    .iter()
                    .filter(|c| render::is_markdown(&c.path))
                    .count();
            }
            running_procs += procs::runs_in(cx, scope_id, &r.path)
                .filter(|p| p.read(cx).running())
                .count();
            if let Some(p) = named
                .activity
                .monitors()
                .get(&r.path)
                .and_then(|m| m.latest(cx))
                .filter(|res| res.error.is_none())
                .and_then(|res| res.value.as_ref()?.first())
            {
                match p.status {
                    PipelineStatus::Failed => ci_failed = true,
                    PipelineStatus::Running | PipelineStatus::Pending => ci_running = true,
                    PipelineStatus::Success => ci_passed = true,
                    _ => {}
                }
            }
        }
        let changes_label = if changed_count > 0 {
            format!("{changed_count} changed")
        } else {
            "Changes".into()
        };
        let preview_label = if docs_count > 0 {
            format!(
                "{docs_count} {}",
                if docs_count == 1 { "doc" } else { "docs" }
            )
        } else {
            "Preview".into()
        };
        let ci_badge = if ci_failed {
            Some(("CI ✗", Signal::Fail))
        } else if ci_running {
            Some(("CI …", Signal::Pulse))
        } else if ci_passed {
            Some(("CI ✓", Signal::Ready))
        } else {
            None
        };
        let (checks_label, checks_signal) = match (findings_count, ci_badge) {
            (n, Some((ci, sig))) if n > 0 => (
                format!("{n} {} · {ci}", if n == 1 { "finding" } else { "findings" }),
                Some(if sig == Signal::Ready {
                    Signal::Wait
                } else {
                    sig
                }),
            ),
            (n, None) if n > 0 => (
                format!("{n} {}", if n == 1 { "finding" } else { "findings" }),
                Some(Signal::Wait),
            ),
            (0, Some((ci, sig))) => (ci.into(), Some(sig)),
            _ => ("Council & CI".into(), None),
        };
        let procs_label = if running_procs > 0 {
            format!("{running_procs} running")
        } else {
            "Processes".into()
        };

        let t = theme(cx);
        let overlaps = named.overlaps.as_ref().and_then(|i| i.loaded(cx));
        let turns_count = turns.len();
        let chats = chat::chats_of(w.scope().id(), w.session_id(), cx);
        let chats_count = chats.len();
        let left_meta = format!(
            "{turns_count} {} · {chats_count} {}",
            if turns_count == 1 { "turn" } else { "turns" },
            if chats_count == 1 { "chat" } else { "chats" },
        );

        let chips = div()
            .id("room.chips")
            .test_support()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space::XS)
            .child(screens::count_chip(
                "room.chip.changes",
                "panel.changes",
                changes_label,
                (changed_count > 0).then_some(Signal::Wait),
                cx,
            ))
            .child(screens::count_chip(
                "room.chip.preview",
                "room.preview",
                preview_label,
                None,
                cx,
            ))
            .child(screens::count_chip(
                "room.chip.checks",
                "room.checks",
                checks_label,
                checks_signal,
                cx,
            ))
            .child(screens::count_chip(
                "room.chip.processes",
                "room.processes",
                procs_label,
                (running_procs > 0).then_some(Signal::Ready),
                cx,
            ));

        let left_head = ui::band(div(), cx)
            .flex()
            .flex_none()
            .flex_wrap()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap(space::SM)
            .min_h(room_size::band())
            .px(space::LG)
            .py(space::XS)
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(text::small())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child("Chats, group & commits"),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(left_meta),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(space::SM)
                    .child(chips)
                    .child(
                        ui::quiet_button("room.chatOnly", "Chat only", cx)
                            .test_support()
                            .h(segment::height())
                            .on_hint_click(|_, w, cx| shell::enter_chat_only(w, cx)),
                    ),
            );

        let left_body = div()
            .id("room.left")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(space::LG)
            .gap(space::LG)
            .when(!waiting.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::XS)
                        .child(section_label("overview.needsYou", "Needs you", cx))
                        .children(waiting),
                )
            })
            .when_some(overlaps, |d, overlaps| {
                if let Some(error) = &overlaps.error {
                    return d.child(
                        div()
                            .text_color(theme(cx).warning)
                            .child(format!("Could not check worktree overlap · {error}")),
                    );
                }
                let rows = overlaps.value.as_deref().unwrap_or_default();
                d.children(overlaps::block(
                    rows,
                    named.overlaps_open,
                    &named.overlap_files,
                    cx,
                ))
            })
            .when(!running.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::XS)
                        .child(section_label("overview.running", "Running", cx))
                        .children(running),
                )
            })
            .child(chats::block(
                chats,
                &turns,
                &named.expanded_turns,
                &named.expanded_chats,
                cx,
            ))
            .child(named.tasks.clone())
            .child(room::group_section(&group, cx))
            .child(room::commits_section(&commits, repos.len() > 1, cx))
            .when(!statuses.is_empty(), |d| {
                d.child(status::block(statuses, cx))
            })
            .when(start, |d| d.child(start_actions(cx)));

        let prompt_bar = div()
            .id("room.prompt")
            .test_support()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::SM)
            .p(space::MD)
            .border_t_1()
            .border_color(t.line)
            .bg(t.card)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(ui::input(&named.prompt, cx).id("room.prompt.input")),
            )
            .child(
                ui::primary_button("room.prompt.send", "Send", cx)
                    .test_support()
                    .h(segment::height())
                    .on_hint_click(cx.listener(|this, _, w, cx| this.send_quick_prompt(w, cx))),
            );

        let left_col = div()
            .id("room.leftCol")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .size_full()
            .child(left_head)
            .child(left_body)
            .child(prompt_bar);

        div()
            .id("session.room")
            .test_support()
            .flex()
            .flex_1()
            .size_full()
            .min_w_0()
            .min_h_0()
            .child(left_col)
            .into_any_element()
    }
}

fn worktree_problems(set: &Workset, cx: &App) -> Option<AnyElement> {
    let workspace = Workspace::get(cx);
    let labels = set
        .members
        .iter()
        .filter(|m| m.state != MemberState::Ready)
        .map(|m| {
            let name = workspace.name_of(&m.repo);
            let name = if name == m.repo {
                util::folder_name(name)
            } else {
                name
            };
            format!("{} · {}", name, m.state.label())
        })
        .collect::<Vec<_>>();
    if labels.is_empty() {
        return None;
    }
    let set = set.clone();
    Some(
        ui::card(div(), cx)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space::MD)
            .p(space::MD)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(text::small())
                    .text_color(theme(cx).wait)
                    .children(labels.into_iter().map(|label| div().child(label))),
            )
            .child(
                ui::button("overview.provision", "Worktree details…", cx)
                    .test_support()
                    .h(segment::height())
                    .on_hint_click(move |_, w, cx| super::provision::recover(set.clone(), w, cx)),
            )
            .into_any_element(),
    )
}

fn start_actions(cx: &App) -> impl IntoElement + use<> {
    div()
        .id("overview.start")
        .test_support()
        .flex()
        .flex_wrap()
        .gap(space::SM)
        .child(
            ui::quiet_button("overview.chat", "New chat", cx)
                .test_support()
                .on_hint_click(|_, w, cx| crate::chat::choose_chat(w, cx)),
        )
        .child(
            ui::button("overview.openFile", "Open a file…", cx)
                .test_support()
                .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "file.goto")),
        )
        .child(
            ui::button("overview.terminal", "Terminal", cx)
                .test_support()
                .on_hint_click(|_, w, cx| {
                    search::choose_checkout(
                        "Choose checkout for terminal",
                        |repo, w, cx| {
                            crate::terminal::open_tab(repo, w, cx);
                        },
                        w,
                        cx,
                    )
                }),
        )
}

pub(super) fn section_label<L: Into<SharedString>>(
    id: &'static str,
    label: L,
    cx: &App,
) -> impl IntoElement + use<L> {
    let label: SharedString = label.into();
    div()
        .id(id)
        .test_support()
        .aria_label(label.clone())
        .min_w_0()
        .truncate()
        .text_size(text::label())
        .text_color(theme(cx).muted)
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.to_uppercase())
}

fn heading(id: &'static str, label: &'static str, cx: &App) -> impl IntoElement + use<> {
    div()
        .id(id)
        .test_support()
        .aria_label(label)
        .flex_none()
        .text_size(text::page())
        .text_color(theme(cx).fg)
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

fn sync_line(s: &RepoStatus) -> Option<String> {
    s.head.as_ref()?;
    let upstream = s.upstream.as_deref()?;
    if s.upstream_gone {
        return Some(format!("{upstream} is gone"));
    }
    Some(match (s.ahead, s.behind) {
        (0, 0) => format!("Up to date with {upstream}"),
        (ahead, 0) => format!("↑{ahead} ahead of {upstream}"),
        (0, behind) => format!("↓{behind} behind {upstream}"),
        (ahead, behind) => format!("↑{ahead} ↓{behind} diverged from {upstream}"),
    })
}

fn file_row(repo: &str, change: &FileChange, cx: &App) -> impl IntoElement + use<> {
    let t = theme(cx);
    let st = util::status_of(change);
    let diff = DiffDoc {
        repo: repo.into(),
        path: change.path.clone(),
        orig_path: change.orig_path.clone(),
        left: Side::Head,
        right: Side::Worktree,
    };
    let menu_doc = diff.clone();
    let tip = ui::change_tip(&change.path, change.orig_path.as_deref());
    ui::pressable(SharedString::from(format!(
        "overview.file.{repo}/{}",
        change.path
    )))
    .test_support()
    .tab_index(0)
    .role(Role::Button)
    .aria_label(change.path.clone())
    .h(room_size::row())
    .w_full()
    .min_w_0()
    .gap(space::SM)
    .pl(space::XL)
    .pr(space::MD)
    .rounded(radius::BADGE)
    .hover(|d| d.bg(t.hover))
    .focus_visible(|d| d.bg(t.hover).shadow(vec![ui::marker(cx)]))
    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
    .child(ui::status(st, cx))
    .child(ui::change_label(
        &change.path,
        change.orig_path.as_deref(),
        st,
        cx,
    ))
    .on_context_menu(move |_| crate::files::change_menu(menu_doc.clone(), st))
    .on_hint_click(move |e, w, cx| {
        if e.modifiers().alt {
            dock::open_beside(Doc::Diff(diff.clone()), true, true, w, cx);
        } else {
            show_diff(cx, diff.clone(), false);
        }
    })
}
