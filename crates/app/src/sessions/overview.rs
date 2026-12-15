mod activity;
mod changes;
mod chats;
mod checkouts;
mod overlaps;
mod room;
mod status;
mod tasks;

use std::collections::{HashMap, HashSet};

use detached_core::processes::Entry as ProcEntry;
use detached_core::sessions::{MAIN, MemberState, Overlap, Workset};
use detached_core::types::{FileChange, RepoStatus};
use gpui_kit::base::{ElementExt, TestSupportExt};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, EntityId, FontWeight, Global,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, prelude::FluentBuilder,
};
use kernel::{
    activity::Activity, doc::Doc, doc::Location, proc as procs, resource::Interest,
    session::PromptState, waiting::Waiting, workset, workspace::Workspace,
};

use crate::dock::{self, DocKind};
use crate::files::{DiffDoc, Side, show_diff};
use crate::repos::status::CheckoutStatus;
use crate::{actions, chat, forge, processes, search, shell, util};
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::theme::{mono, room as room_size, segment};
use ui::{self, GAP, radius, space, text, theme};

use activity::OverviewActivity;
use changes::WorkingChanges;
use room::PreviewPane;

pub(super) struct OverviewDoc;

struct OpenReview(String, String);

impl Global for OpenReview {}

pub(crate) fn open_review(session: &str, window: &mut Window, cx: &mut App) {
    super::select(session, window, cx);
    let w = Workspace::get(cx);
    if let Some(workspace) = w.id()
        && w.session_id() == session
    {
        cx.set_global(OpenReview(workspace.into(), session.into()));
        dock::open_doc(Doc::SessionOverview, true, window, cx);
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

    fn activated(&self, view: &AnyView, _: &mut Window, cx: &mut App) {
        if let Ok(view) = view.clone().downcast::<Overview>()
            && let Some(named) = &view.read(cx).named
        {
            named.changes.read(cx).raise(cx);
        }
    }

    fn title(&self, _: &Doc, _: Option<&AnyView>, cx: &App) -> SharedString {
        if Workspace::get(cx).session_id() == MAIN {
            "Checkouts".into()
        } else {
            "Session room".into()
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lens {
    Changes,
    Preview,
    Council,
    Processes,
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
    lens: Lens,
    narrow: bool,
    right_compact: bool,
    expanded_turns: HashSet<(EntityId, (usize, usize))>,
    expanded_chats: HashSet<EntityId>,
    prompt: Entity<InputState>,
    quick_prompt: Option<(String, String, Task<()>)>,
    _prompt_sub: Subscription,
    changes: Entity<WorkingChanges>,
    _changes_sub: Subscription,
    tasks: Entity<tasks::TaskList>,
    activity: OverviewActivity,
    overlaps: Option<Interest<Vec<Overlap>>>,
    overlaps_open: bool,
    overlap_files: HashSet<(String, String)>,
    preview: PreviewPane,
    pipelines: Option<Entity<forge::Pipelines>>,
    proc_repo: ui::RepoScope,
    proc_defs: HashMap<String, Interest<Vec<ProcEntry>>>,
    proc_embed: Option<(Option<String>, AnyView)>,
}

impl NamedOverview {
    fn new(window: &mut Window, cx: &mut Context<Overview>) -> Self {
        let prompt = cx.new(|cx| InputState::new(window, cx).placeholder("Message session chat…"));
        let _prompt_sub = cx.subscribe_in(&prompt, window, |this, _, e: &InputEvent, w, cx| {
            if matches!(e, InputEvent::PressEnter { .. }) {
                this.send_quick_prompt(w, cx);
            }
        });
        let changes = cx.new(WorkingChanges::new);
        let _changes_sub = cx.observe(&changes, |_, _, cx| cx.notify());
        let ws = Workspace::get(cx);
        Self {
            scope: ws.scope().id().clone(),
            session: ws.session_id().to_string(),
            lens: Lens::Changes,
            narrow: false,
            right_compact: false,
            expanded_turns: HashSet::new(),
            expanded_chats: HashSet::new(),
            prompt,
            quick_prompt: None,
            _prompt_sub,
            changes,
            _changes_sub,
            tasks: cx.new(|cx| tasks::TaskList::new(window, cx)),
            activity: OverviewActivity::new(cx),
            preview: PreviewPane::default(),
            pipelines: None,
            proc_repo: ui::RepoScope::Follow,
            proc_defs: HashMap::new(),
            proc_embed: None,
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

    pub(super) fn set_proc_repo(
        &mut self,
        scope: ui::RepoScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let repo = scope.resolve(Workspace::get(cx)).map(String::from);
        if let Some(named) = self.named.as_mut()
            && named.proc_repo != scope
        {
            named.proc_repo = scope;
            if named.proc_embed.as_ref().is_some_and(|(r, _)| *r != repo) {
                named.proc_embed = Some((repo.clone(), processes::embedded(repo, window, cx)));
            }
            cx.notify();
        }
    }

    pub(super) fn toggle_inline_processes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let repo = self
            .named
            .as_ref()
            .and_then(|n| n.proc_repo.resolve(Workspace::get(cx)))
            .map(String::from);
        if let Some(named) = self.named.as_mut() {
            if named.proc_embed.take().is_none() {
                named.proc_embed = Some((repo.clone(), processes::embedded(repo, window, cx)));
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
        if let Some(named) = self.named.as_mut()
            && cx.try_global::<OpenReview>().is_some_and(|request| {
                named.scope.workspace == request.0 && named.session == request.1
            })
        {
            cx.remove_global::<OpenReview>();
            named.lens = Lens::Changes;
        }
        let repos = Workspace::get(cx).session_repos().to_vec();
        let has_repos = !repos.is_empty();

        let (mut waiting, running, statuses, lens, narrow, right_compact) = {
            let named = self.named.as_mut().expect("named overview");
            if has_repos {
                named.overlaps.get_or_insert_with(|| {
                    Interest::view(workset::overlaps(cx, &named.session), cx)
                });
            } else {
                named.overlaps = None;
            }
            let (waiting, running, statuses) = named.activity.rows(cx);
            if named.lens == Lens::Preview {
                named.preview.sync(&repos, cx);
            }
            if named.lens == Lens::Council {
                if has_repos {
                    named
                        .pipelines
                        .get_or_insert_with(|| cx.new(|cx| forge::Pipelines::embedded(window, cx)));
                } else {
                    named.pipelines = None;
                }
            }
            if named.lens == Lens::Processes {
                let ws = Workspace::get(cx);
                let scope = ws.scope().clone();
                let resolved = named.proc_repo.resolve(ws).map(String::from);
                if named
                    .proc_embed
                    .as_ref()
                    .is_some_and(|(r, _)| *r != resolved)
                {
                    named.proc_embed = resolved.clone().map(|repo| {
                        (
                            Some(repo.clone()),
                            processes::embedded(Some(repo), window, cx),
                        )
                    });
                }
                let active: HashSet<&str> = repos.iter().map(|r| r.path.as_str()).collect();
                named.proc_defs.retain(|p, _| active.contains(p.as_str()));
                for r in &repos {
                    named.proc_defs.entry(r.path.clone()).or_insert_with(|| {
                        Interest::view(procs::definitions_in(cx, scope.clone(), &r.path), cx)
                    });
                }
            }
            (
                waiting,
                running,
                statuses,
                named.lens,
                named.narrow,
                named.right_compact,
            )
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
        let (commits, findings, proc_rows, base_label) = {
            let named = self.named.as_ref().expect("named overview");
            let commits = room::session_commits(&repos, named.activity.monitors(), cx);
            let findings = if lens == Lens::Council {
                room::session_council_findings(&repos, named.activity.monitors(), cx)
            } else {
                vec![]
            };
            let proc_rows = if lens == Lens::Processes {
                room::session_processes(&repos, &named.proc_defs, cx)
            } else {
                vec![]
            };
            let base_of = |path: &str| {
                named
                    .activity
                    .monitors()
                    .get(path)
                    .and_then(|m| m.base(cx))
                    .and_then(|r| r.value.as_ref())
                    .filter(|b| b.comparison.is_ok())
                    .map(|b| b.reference.as_str())
            };
            let base_label = if let Some(path) = named.changes.read(cx).shown_repo(cx) {
                base_of(&path).map(|r| format!("{r} → worktree"))
            } else {
                let mut refs = vec![];
                for r in &repos {
                    if let Some(b) = base_of(&r.path)
                        && !refs.contains(&b)
                    {
                        refs.push(b);
                    }
                }
                (!refs.is_empty()).then(|| format!("{} → worktree", refs.join(", ")))
            };
            (commits, findings, proc_rows, base_label)
        };

        let t = theme(cx);
        let named = self.named.as_ref().expect("named overview");
        let overlaps = named.overlaps.as_ref().and_then(|i| i.loaded(cx));
        let turns_count = turns.len();
        let chats = chat::chats_of(w.scope().id(), w.session_id(), cx);
        let chats_count = chats.len();
        let left_meta = format!(
            "{turns_count} {} · {chats_count} {}",
            if turns_count == 1 { "turn" } else { "turns" },
            if chats_count == 1 { "chat" } else { "chats" },
        );

        let left_head = ui::band(div(), cx)
            .flex()
            .flex_none()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .justify_between()
            .gap(space::SM)
            .h(room_size::band())
            .px(space::LG)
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
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(left_meta),
                    )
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
            .child(room::commits_section(&commits, repos.len() > 1, cx));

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
            .min_h_0()
            .min_w_0()
            .size_full()
            .when(!narrow, |d| d.border_r_1().border_color(t.line))
            .when(narrow, |d| d.border_b_1().border_color(t.line))
            .child(left_head)
            .child(left_body)
            .child(prompt_bar);
        let left_col = if narrow {
            left_col.into_any_element()
        } else {
            let (min, left) = (f32::from(room_size::DIFF_MIN), f32::from(room_size::LEFT));
            let key = format!(
                "room.left.{}.{}",
                w.id().unwrap_or_default(),
                w.session_id()
            );
            ui::pane(key, ui::Edge::Right, left, min, 1400.)
                .named("Session overview divider")
                .flex_shrink(1.)
                .min_w(room_size::DIFF_MIN)
                .h_full()
                .child(left_col)
                .into_any_element()
        };

        let lens_control = ui::segmented::group("room.lenses", cx)
            .test_support()
            .flex_initial()
            .gap(space::XXS)
            .child(lens_button(
                "room.lens.changes",
                "Changes",
                "Changes",
                0,
                lens,
                right_compact,
                cx,
            ))
            .child(lens_button(
                "room.lens.preview",
                "Preview",
                "Preview",
                1,
                lens,
                right_compact,
                cx,
            ))
            .child(lens_button(
                "room.lens.council",
                "Council & CI",
                "Council",
                2,
                lens,
                right_compact,
                cx,
            ))
            .child(lens_button(
                "room.lens.processes",
                "Processes & Files",
                "Processes",
                3,
                lens,
                right_compact,
                cx,
            ));

        let right_trailing: Option<AnyElement> = match lens {
            Lens::Changes => base_label.map(|b| {
                let tip = b.clone();
                div()
                    .id("room.base")
                    .test_support()
                    .aria_label(b.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_right()
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .text_color(t.muted)
                    .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                    .child(b)
                    .into_any_element()
            }),
            Lens::Preview => named.preview.selected().cloned().map(|(repo, path)| {
                ui::quiet_button("room.preview.openSource", "Open source", cx)
                    .test_support()
                    .h(segment::height())
                    .on_hint_click(move |_, _, cx| {
                        crate::files::open(
                            cx,
                            Location {
                                repo: repo.clone(),
                                path: path.clone(),
                                rev: None,
                                line: None,
                                doc: None,
                            },
                        );
                    })
                    .into_any_element()
            }),
            Lens::Council => None,
            Lens::Processes => None,
        };

        let right_head = ui::band(div(), cx)
            .flex()
            .flex_none()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .justify_between()
            .gap(space::SM)
            .h(room_size::band())
            .px(if right_compact { space::MD } else { space::LG })
            .child(lens_control)
            .children(right_trailing);

        let proc_repo = named.proc_repo.clone();
        let proc_embed = named.proc_embed.as_ref().map(|(_, view)| view.clone());
        let right_body: AnyElement = match lens {
            Lens::Changes => {
                let changes = named.changes.clone();
                div()
                    .id("room.pane.changes")
                    .test_support()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .when(!has_repos, |d| {
                        d.child(
                            div()
                                .p(space::LG)
                                .text_size(text::body())
                                .text_color(t.muted)
                                .child("No active worktrees"),
                        )
                    })
                    .when(has_repos, |d| d.child(changes))
                    .when(start, |d| {
                        d.child(div().p(space::LG).child(start_actions(cx)))
                    })
                    .into_any_element()
            }
            Lens::Preview => named.preview.render(&repos, cx),
            Lens::Council => {
                room::council_ci_lens(&repos, &findings, statuses, named.pipelines.as_ref(), cx)
            }
            Lens::Processes => room::processes_files_lens(
                &repos,
                &proc_rows,
                &proc_repo,
                proc_embed.as_ref(),
                window,
                cx,
            ),
        };

        let right_this = cx.weak_entity();
        let right_col = div()
            .id("room.rightCol")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(room_size::DIFF_MIN)
            .min_h_0()
            .on_prepaint(move |bounds, window, cx| {
                let next_compact = bounds.size.width < room_size::lens_compact();
                if next_compact != right_compact {
                    window.defer(cx, move |_, cx| {
                        let _ = right_this.update(cx, |this, cx| {
                            if let Some(named) = this.named.as_mut() {
                                named.right_compact = next_compact;
                                cx.notify();
                            }
                        });
                    });
                }
            })
            .child(right_head)
            .child(right_body);

        let this = cx.weak_entity();
        div()
            .id("session.room")
            .test_support()
            .flex()
            .when(narrow, |d| d.flex_col().overflow_y_scroll())
            .flex_1()
            .size_full()
            .min_w_0()
            .min_h_0()
            .on_prepaint(move |bounds, window, cx| {
                let next_narrow = bounds.size.width < room_size::TWO_COL;
                if next_narrow != narrow {
                    window.defer(cx, move |_, cx| {
                        let _ = this.update(cx, |this, cx| {
                            if let Some(named) = this.named.as_mut() {
                                named.narrow = next_narrow;
                                cx.notify();
                            }
                        });
                    });
                }
            })
            .child(left_col)
            .child(right_col)
            .into_any_element()
    }
}

const LENSES: [Lens; 4] = [Lens::Changes, Lens::Preview, Lens::Council, Lens::Processes];

fn lens_button(
    id: &'static str,
    full_label: &'static str,
    compact_label: &'static str,
    index: usize,
    current: Lens,
    compact: bool,
    cx: &Context<Overview>,
) -> impl IntoElement + use<> {
    let t = theme(cx);
    let target = LENSES[index];
    let on = current == target;
    let shown = if compact { compact_label } else { full_label };
    let me = cx.entity();
    ui::segmented::on_arrows(
        ui::pressable_shrink(id)
            .tab_index(0)
            .test_support()
            .role(Role::Tab)
            .aria_label(full_label)
            .aria_toggled(on.into())
            .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
            .tooltip(move |w, cx| Tooltip::new(full_label).build(w, cx))
            .h(segment::height())
            .px(if compact { space::SM } else { segment::PAD })
            .rounded(radius::SEGMENT)
            .text_size(text::small())
            .font_weight(if on {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if on { t.fg } else { t.muted })
            .when(on, |b| b.bg(t.segment_bg).shadow(vec![ui::marker(cx)]))
            .when(!on, |b| b.hover(|s| s.text_color(t.fg)))
            .on_hint_click(cx.listener(move |this, _, _, cx| {
                if let Some(named) = this.named.as_mut() {
                    named.lens = target;
                    cx.notify();
                }
            }))
            .child(div().min_w_0().truncate().child(shown)),
        index,
        LENSES.len(),
        move |next, _, cx| {
            me.update(cx, |this, cx| {
                if let Some(named) = this.named.as_mut() {
                    named.lens = LENSES[next];
                    cx.notify();
                }
            });
        },
    )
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
