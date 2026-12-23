//! The window: the menu, the open page, the panel beside a mission's chat, the ground under them.

mod controls;
mod data;
mod ground;
mod head;
mod menu;
mod mission;
mod missions;
mod news;
mod place;
pub(crate) mod popups;
mod remote_state;
mod stubs;
mod view;

use std::collections::HashMap;

use detached_core::limits::Snapshot;
use detached_core::plugins::Plugin;
use gpui_kit::{
    AnyView, AnyWindowHandle, App, AppContext, Context, Entity, EntityId, FocusHandle, IntoElement,
    Pixels, Size, Subscription, TitlebarOptions, Window, WindowDecorations, WindowOptions, point,
    px, size,
};
use kernel::activity::Activity;
use kernel::calls::ScopeId;
use kernel::council::{Rounds, fixes, live};
use kernel::resource::Interest;
use kernel::update::Update;
use kernel::waiting::Waiting;
use kernel::workspace::{Event, Workspace};
use kernel::{invalidate, proc, session};

use crate::actions::{self, Group, Registration};
use crate::notices::Notices;
use crate::status_bar::{PathBar, StatusBar};
use crate::{dock, keymap, pages, window};
use ui::key_hints::Labels;

pub use crate::window::{Foot, ShellView, foot, main_window, overlay};
pub(crate) use crate::window::{
    active_view, close_overlay, main_active, open_overlay, overlay_active,
};
pub(crate) use controls::{
    current_view, enter_session, label_key, menu_shown, set_menu, show_labels_after_palette,
    show_overview,
};
use controls::{menu_beside, shell, toggle_chat_alone, toggle_menu, toggle_panel};

fn register_hosts(cx: &mut App) {
    window::register_controls(cx, window::Controls { enter_session });
    dock::register_shell_host(
        cx,
        dock::ShellHost {
            enter_session,
            active_view: |cx| {
                window::active_view(cx).map(|v| match v {
                    ShellView::Overview => dock::HostView::Overview,
                    ShellView::Session => dock::HostView::Session,
                    ShellView::Page => dock::HostView::Other,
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

type Act = fn(&mut Window, &mut App);

fn register_guides(cx: &mut App) {
    let step = |target, title, body, prepare: crate::tour::Prepare| crate::tour::Step {
        target,
        title,
        body,
        chord: None,
        prepare: Some(prepare),
    };
    let menu = crate::tour::prepare_overview;
    let events = |w: &mut Window, cx: &mut App| {
        crate::tour::prepare_overview(w, cx);
        pages::open(pages::EVENTS, w, cx);
    };
    let guides = [
        (
            "rail-events",
            "0.9.3",
            30,
            "Events",
            vec![step(
                "events",
                "Warnings and actions",
                "A failed pipeline and open findings of Council stand first. Press a row to read the log or to open the findings. What happened in this run follows, by day.",
                events,
            )],
        ),
        (
            "new-window",
            "0.11.0",
            10,
            "The new window",
            vec![
                step(
                    "page.today",
                    "Start here",
                    "Say what to do and where. What waits for you, works and is ready stands below.",
                    menu,
                ),
                step(
                    "missions",
                    "Your missions",
                    "They stand by what they need: an answer, time, or nothing. A press opens the chat of one.",
                    menu,
                ),
                step(
                    "mission.panel.hide",
                    "Everything of a mission in one panel",
                    "Its next step, changes and files. A terminal, processes, the log and more are behind +.",
                    crate::tour::prepare_session,
                ),
                step(
                    "menu.more",
                    "The rest",
                    "Issues, merge requests, pipelines, events, docs and processes of the whole workspace.",
                    menu,
                ),
            ],
        ),
    ];
    for (id, since, order, title, steps) in guides {
        let guide = crate::tour::Guide {
            id,
            since,
            welcome: false,
            order,
            title,
            steps,
        };
        crate::tour::register_guide(cx, guide);
    }
}

/// Registers shell navigation actions before the window opens.
pub fn register(cx: &mut App) -> Vec<Registration> {
    register_hosts(cx);
    register_guides(cx);
    dock::register_strip_ends(
        cx,
        dock::StripEnds {
            lead: |window, cx| {
                mission::chat_is_behind(window, cx).then(|| head::back_to_chat().into_any_element())
            },
            trail: |cx| dock::chat(cx).map(|_| head::wide(cx).into_any_element()),
        },
    );
    stubs::register(cx);
    let view = |cx: &mut App, id: &'static str, title: &'static str, run: Act| {
        actions::register(cx, id, title, Group::View, run)
    };
    vec![
        view(cx, "panel.repositories", "Repositories", |w, cx| {
            pages::open(pages::REPOSITORIES, w, cx)
        }),
        view(cx, "panel.machines", "Machines", |w, cx| {
            pages::open(pages::MACHINES, w, cx)
        }),
        view(cx, "panel.sessions", "Show or Hide the Menu", toggle_menu),
        view(
            cx,
            "panel.rightRail",
            "Show or Hide the Panel",
            toggle_panel,
        ),
        actions::register_when(
            cx,
            "session.rename",
            "Rename the Mission",
            Group::View,
            |cx| Workspace::get(cx).session_id() != detached_core::sessions::MAIN,
            missions::rename_current,
        ),
        view(
            cx,
            "session.chatOnly",
            "Only the Chat, and Back",
            toggle_chat_alone,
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
const MIN_SIZE: Size<Pixels> = size(px(800.), px(600.));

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
    popups::alerts::start(cx);
}

pub fn dismiss_alerts(cx: &mut App) {
    popups::alerts::dismiss(cx);
}

pub struct Shell {
    labels: Labels,
    labels_after_palette: bool,
    which_pending: bool,
    /// The page of the last frame.
    page: pages::Page,
    /// The page of a narrow window the menu is over.
    menu_over: Option<pages::Page>,
    renaming: Option<missions::Renaming>,
    content: Option<Entity<view::Content>>,
    branches: Vec<AnyView>,
    center: Vec<AnyView>,
    right: Vec<AnyView>,
    beside_machine: Vec<AnyView>,
    overlays: Vec<AnyView>,
    overlay_layer: Entity<ui::Overlay>,
    review_bases: HashMap<EntityId, Interest<detached_core::api::SessionBase>>,
    plugins: (kernel::calls::ScopeId, Interest<Vec<Plugin>>),
    quota: Interest<Snapshot>,
    tasks: Interest<kernel::workset::tasks::Tasks>,
    history_places: std::collections::BTreeMap<String, Vec<String>>,
    chat_history: Vec<Interest<kernel::calls::ArchiveHistory>>,
    plugin_tabs: Vec<Registration>,
    plugin_keys: Vec<(String, String)>,
    observed: HashMap<EntityId, Subscription>,
    remote_rounds: HashMap<(ScopeId, String), Interest<Rounds>>,
    status: Entity<StatusBar>,
    path: Entity<PathBar>,
    notices: Entity<Notices>,
    focus: FocusHandle,
    blocked: bool,
    synced: Option<()>,
    _place: Entity<place::Keeper>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    fn invalidate_all(&mut self) {
        self.synced = None;
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::appearance::init(cx);
        ui::theme::sync(window, cx);
        let workspace = window::workspace(window, cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        dock::new_window(window, cx);
        let overlay_layer = cx.new(ui::Overlay::new);
        ui::overlay::bind_window(window, &overlay_layer, cx);
        ui::screen::init(cx);
        let scope = workspace.read(cx).scope().clone();
        let plugin_scope = scope.id().clone();
        let plugins_interest = Interest::observe_view(
            kernel::plugins::list(cx, scope.clone()),
            true,
            |this: &mut Self, _| this.synced = None,
            cx,
        );
        let quota = Interest::shared_view(session::limits::get(cx, scope.clone()), cx);
        let tasks = Interest::shared_view(kernel::workset::tasks::get(cx, scope), cx);
        let hosts = crate::remote::Hosts::global(cx);
        window.on_window_should_close(cx, dock::confirm_window_close);
        let subscriptions = vec![
            // The app's chords need focus inside the shell's key context.
            cx.on_focus_lost(window, |this, window, cx| {
                window.focus(&this.focus, cx);
            }),
            cx.observe_pending_input(window, |this, window, _| {
                let pending = window.has_pending_keystrokes();
                if std::mem::replace(&mut this.which_pending, pending) || pending {
                    window.refresh();
                }
            }),
            // Deferred: dock calls back into the shell, which is mid-update here.
            cx.observe_in(&workspace, window, |this, _, window, cx| {
                this.invalidate_all();
                window.defer(cx, dock::ensure_pinned);
                cx.notify();
            }),
            cx.observe(&Activity::global(cx), |_, _, cx| cx.notify()),
            cx.observe(&Update::global(cx), |_, _, cx| cx.notify()),
            cx.observe(&Waiting::global(cx), |_, _, cx| cx.notify()),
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
                this.synced = None;
                cx.notify();
            }),
            cx.observe_global::<kernel::chat::Chats>(|this, cx| {
                this.synced = None;
                cx.notify();
            }),
            proc::observe_runs(cx),
            live::observe_all(cx, |this, cx| {
                this.synced = None;
                cx.notify();
            }),
            fixes::observe_all(cx, |this, cx| {
                this.synced = None;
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
                    let (scope, session, doc, keep) =
                        (scope.clone(), session.clone(), doc.as_ref().clone(), *keep);
                    window.defer(cx, move |window, cx| {
                        let w = Workspace::get(cx);
                        if *w.scope().id() == scope && w.session_id() == session {
                            dock::open_doc(doc, keep, window, cx);
                        }
                    });
                } else if matches!(e, Event::SessionChanged) {
                    let main = w.read(cx).session_id() == detached_core::sessions::MAIN;
                    // A repository's page is one of the main checkouts.
                    if !main || !pages::is_open(pages::REPOSITORY, window, cx) {
                        pages::open(pages::MISSION, window, cx);
                    }
                    this.renaming = None;
                    this.invalidate_all();
                    window.defer(cx, dock::restore);
                } else if matches!(e, Event::Switched) {
                    pages::reset(window, cx);
                    this.renaming = None;
                    this.invalidate_all();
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
                        popups::alerts::dismiss(cx);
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
        window::set_active_view(ShellView::Overview, cx);
        let window::Slots {
            foot: mut slots,
            overlays,
        } = window::slots(cx);
        slots.sort_by_key(|(_, order, _)| *order);
        let mut bar = |slot| {
            let views = slots.iter().filter(|(s, ..)| *s == slot);
            views.map(|(.., view)| view(window, cx)).collect()
        };
        Shell {
            labels: Labels::default(),
            labels_after_palette: false,
            which_pending: false,
            page: pages::Page::new(pages::TODAY),
            menu_over: None,
            renaming: None,
            content: None,
            branches: bar(Foot::Branch),
            center: bar(Foot::Center),
            right: bar(Foot::Right),
            beside_machine: bar(Foot::Machine),
            overlays: overlays.iter().map(|view| view(window, cx)).collect(),
            overlay_layer,
            review_bases: HashMap::new(),
            plugins: (plugin_scope, plugins_interest),
            quota,
            tasks,
            history_places: Default::default(),
            chat_history: vec![],
            plugin_tabs: vec![],
            plugin_keys: vec![],
            observed: HashMap::new(),
            remote_rounds: HashMap::new(),
            status: cx.new(StatusBar::new),
            path: cx.new(PathBar::new),
            notices: cx.new(Notices::new),
            focus,
            blocked: false,
            synced: None,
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
