//! The Stillness three-zone window: title bar, left rail (full or slim), center (Overview or
//! session dock), right rail (Working now, Events, Processes), overlay layer and notices.

mod controls;
mod data;
mod overview;
mod place;
pub(crate) mod popups;
mod rails;
mod readiness;
mod remote_state;
mod review;
mod stubs;
mod title_bar;
mod view;

use std::collections::HashMap;

use detached_core::limits::Snapshot;
use detached_core::plugins::Plugin;
use detached_core::types::Pipeline;
use gpui_kit::{
    AnyView, AnyWindowHandle, App, AppContext, Context, Entity, EntityId, FocusHandle, Pixels,
    Size, Subscription, TitlebarOptions, Window, WindowDecorations, WindowOptions, point, px, size,
};
use kernel::activity::Activity;
use kernel::calls::ScopeId;
use kernel::council::{Rounds, fixes, live};
use kernel::doc::Doc;
use kernel::resource::Interest;
use kernel::update::Update;
use kernel::waiting::Waiting;
use kernel::workspace::{Event, Workspace};
use kernel::{invalidate, proc, session};

use crate::actions::{self, Group, Registration};
use crate::notices::Notices;
use crate::status_bar::{PathBar, StatusBar};
use crate::{chat, dock, keymap, pages, window};
use ui::grip;
use ui::key_hints::Labels;

pub use crate::window::{ShellView, TopBar, main_window, overlay, top_bar};
pub(crate) use crate::window::{
    Side, active_view, close_overlay, main_active, open_overlay, overlay_active, popover_anchor,
    replace_overlay, reposition_overlay,
};
use controls::{SIDES, mission_beside, open_review, review_action, right_rail_allowed, shell};
pub(crate) use controls::{
    active_chat_only, anchored_event, clear_side_previews, current_view, enter_session,
    explorer_fold_gain, focused_card, is_chat_only, label_key, mission_peek_snapshot, preview_side,
    set_anchored_event, set_focused_card, set_side, show_labels_after_palette, show_overview,
    show_review, side_open, toggle_all_events, toggle_chat_only, toggle_side,
};

fn register_hosts(cx: &mut App) {
    window::register_controls(
        cx,
        window::Controls {
            enter_session,
            current_view,
            side_open,
            set_side,
            toggle_side,
            preview_side,
        },
    );
    dock::register_shell_host(
        cx,
        dock::ShellHost {
            enter_session,
            explorer_fold_gain,
            fold_explorer: |w, cx| set_side(Side::Explorer, false, w, cx),
            active_view: |cx| {
                window::active_view(cx).map(|v| match v {
                    ShellView::Overview => dock::HostView::Overview,
                    ShellView::Session => dock::HostView::Session,
                    ShellView::Review | ShellView::ChatOnly => dock::HostView::Other,
                })
            },
            main_window: window::main_window,
        },
    );
    dock::register_close_policy(
        cx,
        dock::ClosePolicy {
            quits_on_close: crate::owner::quits_on_close,
            stay_on_close: crate::owner::stay_on_close,
        },
    );
}

fn register_guides(cx: &mut App) {
    let open_right = |w: &mut Window, cx: &mut App| {
        crate::tour::prepare_overview(w, cx);
        preview_side(Side::Right, true, w, cx);
    };
    crate::tour::register_guide(
        cx,
        crate::tour::Guide {
            id: "rail-events",
            since: "0.9.3",
            welcome: false,
            order: 30,
            title: "Right rail events",
            steps: vec![
                crate::tour::Step {
                    target: "title.rightRail",
                    title: "Right rail events",
                    body: "Toggle the right rail to track active work and events grouped per round—one row per Council round, CI failure, or notice.",
                    chord: Some(crate::tour::Chord::Action("panel.rightRail")),
                    prepare: Some(open_right),
                },
                crate::tour::Step {
                    target: "right.events",
                    title: "Warnings and actions",
                    body: "A warning dot marks open Council findings or a failed pipeline; hover to see why it is there. Click a row to open Council or inspect the failure log, and clear read items when done.",
                    chord: None,
                    prepare: Some(open_right),
                },
            ],
        },
    );
}

/// Registers shell navigation actions before the window opens.
pub fn register(cx: &mut App) -> Vec<Registration> {
    register_hosts(cx);
    register_guides(cx);
    stubs::register(cx);
    vec![
        actions::register(
            cx,
            "waiting.show",
            "Needs you",
            Group::View,
            popups::ask_sheet::toggle,
        ),
        actions::register(cx, "panel.overview", "Overview", Group::View, show_overview),
        actions::register(cx, "panel.review", "Review", Group::View, open_review),
        actions::register(cx, "review.merge", "Accept & Merge", Group::Vcs, |w, cx| {
            review_action(w, cx, |r, _, cx| r.merge(cx));
        }),
        actions::register(
            cx,
            "review.confirm",
            "Confirm Acceptance",
            Group::Vcs,
            |w, cx| review_action(w, cx, |r, _, cx| r.confirm(cx)),
        ),
        actions::register(
            cx,
            "review.next",
            "Next in Review",
            Group::Navigate,
            |w, cx| review_action(w, cx, |r, _, cx| r.step(1, cx)),
        ),
        actions::register(
            cx,
            "review.prev",
            "Previous in Review",
            Group::Navigate,
            |w, cx| review_action(w, cx, |r, _, cx| r.step(-1, cx)),
        ),
        actions::register(
            cx,
            "review.rework",
            "Rework via Diff Notes",
            Group::Vcs,
            |w, cx| review_action(w, cx, review::Review::rework),
        ),
        actions::register(
            cx,
            "review.skip",
            "Skip in Review",
            Group::Navigate,
            |w, cx| review_action(w, cx, |r, _, cx| r.skip(cx)),
        ),
        actions::register(
            cx,
            "panel.rightRail",
            "Show or Hide Right Rail",
            Group::View,
            |w, cx| {
                if current_view(w, cx).is_some_and(|v| right_rail_allowed(v, cx)) {
                    toggle_side(Side::Right, w, cx);
                }
            },
        ),
        actions::register(
            cx,
            "session.chatOnly",
            "Chat Only",
            Group::View,
            toggle_chat_only,
        ),
        actions::register_with_context(
            cx,
            "peek.toggle",
            "Quick Look / Peek",
            Group::View,
            |window, cx| window.is_none_or(|window| popups::can_peek(window, cx)),
            popups::peek_toggle,
        ),
        actions::register(
            cx,
            "hints.open",
            "Show Navigation Labels",
            Group::Navigate,
            |w, cx| {
                if keymap::navigating(w)
                    && !cx.has_active_drag()
                    && let Some(shell) = shell(w, cx)
                {
                    shell.update(cx, |s, cx| s.labels.open(w, cx));
                    w.refresh();
                }
            },
        ),
    ]
}

const SIZE: Size<Pixels> = size(px(1400.), px(900.));
const MIN_SIZE: Size<Pixels> = size(px(900.), px(600.));

pub fn window_options(cx: &App) -> WindowOptions {
    let (bounds, display_id) = place::window_bounds(cx);
    WindowOptions {
        window_bounds: Some(bounds),
        display_id,
        window_min_size: Some(MIN_SIZE),
        titlebar: Some(TitlebarOptions {
            title: Some("Detached".into()),
            appears_transparent: true,
            // AppKit adds its 9 pt button inset to the top edge.
            traffic_light_position: Some(point(px(16.), px(12.))),
        }),
        // The title bar moves the window itself, as the kit's does.
        app_owns_titlebar_drag: true,
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some("com.w-devs.detached".into()),
        ..WindowOptions::default()
    }
}

/// Opens the main window; the kernel must be booted.
pub fn open(cx: &mut App) -> gpui_kit::Result<AnyWindowHandle> {
    let options = window_options(cx);
    let (window, _) = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| Shell::new(window, cx))
    })?;
    Ok(window)
}

pub fn start_waiting_alerts(cx: &mut App) {
    popups::waiting_hud::start(cx);
}

pub fn dismiss_waiting_hud(cx: &mut App) {
    popups::waiting_hud::dismiss(cx);
}

pub struct Shell {
    labels: Labels,
    labels_after_palette: bool,
    which_pending: bool,
    view: ShellView,
    chat_only: Option<((String, u32), Entity<chat::ChatView>)>,
    workspaces: Vec<AnyView>,
    branches: Vec<AnyView>,
    explorer: AnyView,
    side_sizes: [Entity<grip::Size>; 3],
    side_overrides: [Option<bool>; 3],
    center: Vec<AnyView>,
    right: Vec<AnyView>,
    overlays: Vec<AnyView>,
    overlay_layer: Entity<ui::Overlay>,
    overview_state: Entity<overview::OverviewState>,
    review: Entity<review::Review>,
    review_bases: HashMap<EntityId, Interest<detached_core::api::SessionBase>>,
    review_previews: HashMap<EntityId, Interest<Vec<detached_core::sessions::acceptance::Row>>>,
    plugins: (kernel::calls::ScopeId, Interest<Vec<Plugin>>),
    quota: Interest<Snapshot>,
    tasks: Interest<kernel::workset::tasks::Tasks>,
    history_places: std::collections::BTreeMap<String, Vec<String>>,
    chat_history: Vec<Interest<kernel::calls::ArchiveHistory>>,
    plugin_tabs: Vec<Registration>,
    plugin_keys: Vec<(String, String)>,
    observed: HashMap<EntityId, Subscription>,
    pipelines: HashMap<(ScopeId, String), Interest<Vec<Pipeline>>>,
    remote_rounds: HashMap<(ScopeId, String), Interest<Rounds>>,
    status: Entity<StatusBar>,
    path: Entity<PathBar>,
    notices: Entity<Notices>,
    focus: FocusHandle,
    review_focus: FocusHandle,
    blocked: bool,
    synced_right_open: Option<bool>,
    cached_cards: Option<(bool, Vec<data::MissionCard>, Vec<data::MissionCard>, usize)>,
    cached_events: Option<(data::EventKey, data::RailEvents)>,
    mission: Option<Entity<crate::sessions::MissionPanel>>,
    _place: Entity<place::Keeper>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    fn invalidate_all(&mut self) {
        self.synced_right_open = None;
        self.cached_cards = None;
        self.cached_events = None;
    }

    fn set_view(&mut self, view: ShellView, window: &mut Window, cx: &mut Context<Self>) {
        if self.view != view {
            self.synced_right_open = None;
        }
        self.view = view;
        let page = match view {
            ShellView::Overview => pages::TODAY,
            _ => pages::MISSION,
        };
        pages::open(page, window, cx);
        window::set_active_view(view, cx);
        self.path.update(cx, |_, cx| cx.notify());
    }

    fn default_focus(&self) -> &FocusHandle {
        if self.view == ShellView::Review && !self.blocked {
            &self.review_focus
        } else {
            &self.focus
        }
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::appearance::init(cx);
        ui::theme::sync(window, cx);
        let workspace = window::workspace(window, cx);
        let (focus, review_focus) = (cx.focus_handle(), cx.focus_handle());
        window.focus(&focus, cx);
        dock::new_window(window, cx);
        let side_sizes = SIDES.map(|side| cx.new(|cx| side.load_size(cx)));
        let overview_state = cx.new(|_| overview::OverviewState::default());
        let overlay_layer = cx.new(ui::Overlay::new);
        ui::overlay::bind_window(window, &overlay_layer, cx);
        ui::screen::init(cx);
        let scope = workspace.read(cx).scope().clone();
        let plugin_scope = scope.id().clone();
        let plugins_interest = Interest::observe_view(
            kernel::plugins::list(cx, scope.clone()),
            true,
            |this: &mut Self, _| this.synced_right_open = None,
            cx,
        );
        let quota = Interest::shared_view(session::limits::get(cx, scope.clone()), cx);
        let tasks = Interest::shared_view(kernel::workset::tasks::get(cx, scope), cx);
        let hosts = crate::remote::Hosts::global(cx);
        window.on_window_should_close(cx, dock::confirm_window_close);
        let mut subscriptions = vec![
            // The app's chords need focus inside the shell's key context.
            cx.on_focus_lost(window, |this, window, cx| {
                window.focus(this.default_focus(), cx);
            }),
            cx.observe_pending_input(window, |this, window, _| {
                let pending = window.has_pending_keystrokes();
                if std::mem::replace(&mut this.which_pending, pending) || pending {
                    window.refresh();
                }
            }),
            cx.observe_self(|this, cx| {
                let visible = match this.view {
                    ShellView::Overview | ShellView::Review => dock::ChatVisibility::Hidden,
                    ShellView::Session => dock::ChatVisibility::Dock,
                    ShellView::ChatOnly => this
                        .chat_only
                        .as_ref()
                        .map_or(dock::ChatVisibility::Hidden, |(key, _)| {
                            dock::ChatVisibility::Single(key.clone())
                        }),
                };
                dock::set_chat_visibility(visible, cx);
            }),
            // Deferred: dock calls back into the shell, which is mid-update here.
            cx.observe_in(&workspace, window, |this, _, window, cx| {
                this.invalidate_all();
                window.defer(cx, dock::ensure_overview);
                cx.notify();
            }),
            cx.observe(&Activity::global(cx), |this, _, cx| {
                this.cached_events = None;
                cx.notify();
            }),
            cx.observe(&Update::global(cx), |_, _, cx| cx.notify()),
            cx.observe(&Waiting::global(cx), |this, _, cx| {
                this.cached_cards = None;
                this.cached_events = None;
                cx.notify();
            }),
            cx.observe(&hosts, |this, _, cx| {
                this.invalidate_all();
                cx.notify();
            }),
            cx.observe(&kernel::settings::Settings::global(cx), |this, _, cx| {
                this.invalidate_all();
                cx.notify();
            }),
            cx.observe(&session::resources::Resources::global(cx), |_, _, cx| {
                cx.notify()
            }),
            cx.observe(&kernel::inbox::Messages::global(cx), |this, _, cx| {
                this.synced_right_open = None;
                this.cached_cards = None;
                cx.notify();
            }),
            cx.observe(&overview_state, |_, _, cx| cx.notify()),
            cx.observe_global::<kernel::chat::Chats>(|this, cx| {
                this.synced_right_open = None;
                this.cached_cards = None;
                cx.notify();
            }),
            proc::observe_runs(cx),
            live::observe_all(cx, |this, cx| {
                this.synced_right_open = None;
                cx.notify();
            }),
            fixes::observe_all(cx, |this, cx| {
                this.synced_right_open = None;
                cx.notify();
            }),
            cx.subscribe_in(&workspace, window, |this, w, e: &Event, window, cx| {
                if let Event::Shown {
                    scope,
                    session,
                    doc,
                    keep,
                } = e
                {
                    if w.read(cx).scope().id() != scope || w.read(cx).session_id() != session {
                        return;
                    }
                    if this.view == ShellView::ChatOnly
                        && let Doc::Chat { repo, n } = doc.as_ref()
                        && let Some(chat) = chat::tab_session(repo, *n, cx)
                    {
                        let key = (repo.clone(), *n);
                        if this
                            .chat_only
                            .as_ref()
                            .is_none_or(|(k, v)| *k != key || !v.read(cx).shows(&chat))
                        {
                            let v = cx.new(|cx| chat::ChatView::new(chat, window, cx));
                            this.chat_only = Some((key, v));
                            this.synced_right_open = None;
                        }
                        cx.notify();
                    } else {
                        this.set_view(ShellView::Session, window, cx);
                        let (scope, session, doc, keep) =
                            (scope.clone(), session.clone(), doc.as_ref().clone(), *keep);
                        window.defer(cx, move |window, cx| {
                            let w = Workspace::get(cx);
                            if *w.scope().id() == scope && w.session_id() == session {
                                dock::open_doc(doc, keep, window, cx);
                            }
                        });
                    }
                } else if matches!(e, Event::SessionChanged) {
                    this.set_view(ShellView::Session, window, cx);
                    this.chat_only = None;
                    this.invalidate_all();
                    window.defer(cx, dock::restore);
                } else if matches!(e, Event::Switched) {
                    pages::reset(window, cx);
                    this.chat_only = None;
                    this.invalidate_all();
                    this.overview_state.update(cx, |s, _| {
                        s.focused_card = None;
                        s.anchored_event = None;
                    });
                    window.defer(cx, dock::restore);
                } else if matches!(e, Event::Changed(_) | Event::Status(_)) {
                    this.invalidate_all();
                    cx.notify();
                }
            }),
            cx.observe_window_bounds(window, |this, _, cx| _ = this.labels.clear(cx)),
            cx.observe_window_appearance(window, |_, window, cx| ui::theme::sync(window, cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    invalidate::activated(cx);
                    cx.defer(|cx| {
                        popups::waiting_hud::dismiss(cx);
                        dock::sync_chat_visibility(cx);
                    });
                } else {
                    if this.labels.clear(cx) {
                        window.refresh();
                    }
                    invalidate::deactivated(cx);
                }
            }),
            cx.observe_window_visibility(window, |_, v, _, cx| {
                invalidate::set_visible(cx, v.is_visible());
                dock::set_visible(v.is_visible(), cx);
            }),
        ];
        for size in &side_sizes {
            subscriptions.push(cx.observe(size, |_, _, cx| cx.notify()));
        }
        window::set_active_view(ShellView::Overview, cx);
        let window::Slots {
            mut top_bar,
            overlays,
        } = window::slots(cx);
        top_bar.sort_by_key(|(_, order, _)| *order);
        let mut bar = |slot| {
            let views = top_bar.iter().filter(|(s, ..)| *s == slot);
            views.map(|(.., view)| view(window, cx)).collect()
        };
        Shell {
            labels: Labels::default(),
            labels_after_palette: false,
            which_pending: false,
            view: ShellView::Overview,
            chat_only: None,
            workspaces: bar(TopBar::Workspace),
            branches: bar(TopBar::Branch),
            center: bar(TopBar::Center),
            right: bar(TopBar::Right),
            explorer: crate::files::explorer(window, cx),
            side_sizes,
            side_overrides: [None; 3],
            overlays: overlays.iter().map(|view| view(window, cx)).collect(),
            overlay_layer,
            overview_state,
            review: cx.new(review::Review::new),
            review_bases: HashMap::new(),
            review_previews: HashMap::new(),
            plugins: (plugin_scope, plugins_interest),
            quota,
            tasks,
            history_places: Default::default(),
            chat_history: vec![],
            plugin_tabs: vec![],
            plugin_keys: vec![],
            observed: HashMap::new(),
            pipelines: HashMap::new(),
            remote_rounds: HashMap::new(),
            status: cx.new(StatusBar::new),
            path: cx.new(PathBar::new),
            notices: cx.new(Notices::new),
            focus,
            review_focus,
            blocked: false,
            synced_right_open: None,
            cached_cards: None,
            cached_events: None,
            mission: None,
            _place: cx.new(|cx| place::Keeper::new(window, cx)),
            _subscriptions: subscriptions,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use detached_core::git::testutil::Sandbox;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{ElementId, TestAppContext};
    use tempfile::TempDir;

    use super::*;
    use kernel::activity::{Activity, Level, Notice};
    use kernel::ui_state;

    /// The shell over a config with no folders.
    fn open_shell(cx: &mut TestAppContext) -> (TempDir, AnyWindowHandle) {
        let Sandbox { dir, state } = Sandbox::new();
        // The workspace's first refresh runs on core threads.
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            // The test clock stands still, so an animation would stay on its first frame.
            cx.set_reduce_motion(true);
            actions::init(cx);
            ui_state::init(dir.path(), cx);
            keymap::bind(&BTreeMap::new(), cx);
            kernel::init(Arc::new(state), cx);
            crate::register(cx);
        });
        let window = cx.update(open).unwrap();
        (dir, window)
    }

    fn act<R>(
        cx: &mut TestAppContext,
        w: AnyWindowHandle,
        f: impl FnOnce(&mut Window, &mut App) -> R,
    ) -> R {
        let r = cx.update_window(w, |_, window, cx| f(window, cx)).unwrap();
        cx.run_until_parked();
        r
    }

    fn checked(cx: &mut TestAppContext, w: AnyWindowHandle, id: &'static str) -> Option<bool> {
        act(cx, w, |window, cx| {
            window.render_frame(cx);
            window.try_find(id).and_then(|e| e.checked())
        })
    }

    fn activity<R>(
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut Activity, &mut Context<Activity>) -> R,
    ) -> R {
        cx.update(|cx| Activity::global(cx).update(cx, f))
    }

    #[gpui_kit::test]
    fn a_closed_shell_is_not_the_main_window(cx: &mut TestAppContext) {
        let (_dir, w) = open_shell(cx);
        act(cx, w, |window, cx| {
            cx.set_quit_mode(gpui_kit::QuitMode::Explicit);
            window.activate_window();
        });
        assert_eq!(cx.read(main_window), Some(w));
        act(cx, w, |window, _| window.remove_window());
        assert_eq!(cx.read(main_window), None);
    }

    #[gpui_kit::test]
    fn the_shell_takes_focus_back_so_its_chords_keep_working(cx: &mut TestAppContext) {
        let (_dir, w) = open_shell(cx);
        act(cx, w, |window, cx| {
            set_side(Side::Explorer, false, window, cx);
            window.blur(cx);
        });
        act(cx, w, |window, cx| window.render_frame(cx));
        act(cx, w, |window, cx| window.press("secondary-1", cx));
        assert_eq!(checked(cx, w, "tree.files"), Some(true));
    }

    #[gpui_kit::test]
    fn a_status_error_opens_its_full_text_and_copies_without_dismissing(cx: &mut TestAppContext) {
        let (_dir, w) = open_shell(cx);
        let full = format!(
            "Could not update the checkout: {}",
            "Git detail. ".repeat(40)
        );
        activity(cx, |a, cx| a.say(full.clone(), true, cx));
        act(cx, w, |window, cx| window.click("status.message", cx));
        let (title, detail) = cx.pending_prompt().expect("error details");
        assert_eq!(title, "Error details");
        assert_eq!(detail, full);

        activity(cx, |a, cx| a.say("A newer failure", true, cx));
        cx.simulate_prompt_answer("Copy");
        cx.run_until_parked();
        let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(copied.as_deref(), Some(full.as_str()));
        assert_eq!(
            activity(cx, |a, _| a.message.as_ref().map(|m| m.text.clone())).as_deref(),
            Some("A newer failure")
        );
        act(cx, w, |window, cx| {
            window.click("status.dismiss_message", cx)
        });
        assert!(activity(cx, |a, _| a.message.is_none()));
    }

    #[gpui_kit::test]
    fn the_message_clears_on_click_and_a_notice_on_close(cx: &mut TestAppContext) {
        let (_dir, w) = open_shell(cx);
        activity(cx, |s, cx| s.say("Fetched 3 of 3 repositories", false, cx));
        act(cx, w, |window, cx| window.click("status.message", cx));
        assert_eq!(activity(cx, |s, _| s.message.clone()), None);

        let id = activity(cx, |s, cx| {
            s.notify(
                Notice {
                    level: Level::Warn,
                    title: "Fetch all: 1 not updated".into(),
                    body: Some("a: diverged".into()),
                    ..Notice::default()
                },
                cx,
            )
        });
        let notice = ElementId::from(("notice", id as usize));
        act(cx, w, |window, cx| {
            window.render_frame(cx);
            assert!(window.find(notice.clone()).visible());
            window.within(notice).click("close", cx)
        });
        assert!(activity(cx, |s, _| s.notices.is_empty()));
    }

    #[gpui_kit::test]
    fn a_running_op_shows_in_the_status_bar_until_cancelled(cx: &mut TestAppContext) {
        let (_dir, w) = open_shell(cx);
        let task = activity(cx, |s, cx| {
            s.run_op(
                "/r",
                "Fetch",
                |core, id, progress| {
                    progress("Receiving objects");
                    core.op(id, |cancel| {
                        while !cancel.load(std::sync::atomic::Ordering::Relaxed) {
                            std::hint::spin_loop();
                        }
                    })
                },
                cx,
            )
        });
        let id = activity(cx, |s, _| s.ops[0].id) as usize;
        let start = Instant::now();
        while activity(cx, |s, _| s.ops[0].line.is_empty()) {
            assert!(
                start.elapsed() < detached_core::testutil::scaled(Duration::from_secs(10)),
                "no progress"
            );
            let tick = cx.executor().timer(Duration::from_millis(10));
            cx.foreground_executor().block_test(tick);
        }
        act(cx, w, |window, cx| {
            window.render_frame(cx);
            window.click(("op.cancel", id), cx)
        });
        cx.foreground_executor().block_test(task);
        cx.run_until_parked();
        assert!(activity(cx, |s, _| s.ops.is_empty()));
    }
}
