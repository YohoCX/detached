//! The window: the menu, the open page, the panel beside a mission's chat, the ground under them.

mod bar;
mod controls;
mod data;
mod ground;
mod head;
mod jobs;
mod limits;
mod menu;
mod mission;
mod missions;
mod place;
pub(crate) mod popups;
mod remote_state;
mod stubs;
mod terminal_strip;
mod view;

use std::collections::HashMap;

use detached_core::limits::Snapshot;
use detached_core::plugins::Plugin;
use gpui_kit::{
    AnyView, AnyWindowHandle, App, AppContext, Context, Entity, EntityId, FocusHandle, IntoElement,
    Pixels, Size, Subscription, TitlebarOptions, Window, WindowDecorations, WindowOptions, px,
    size,
};
use kernel::activity::Activity;
use kernel::calls::{Scope, ScopeId};
use kernel::council::{fixes, live};
use kernel::pty::Shells;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::update::Update;
use kernel::waiting::Waiting;
use kernel::workspace::{self, Event, View, Workspace};
use kernel::{invalidate, proc, session};

use crate::actions::{self, Registration};
use crate::notices::Notices;
use crate::sessions::keep_of_ended;
use crate::terminal::catch_up;
use crate::{appearance, dock, keymap, pages, repos, window};
use dock::{ClosePolicy, HostView, ShellHost, StripEnds, can_hide_panel};
use kit::frame::Labels;

pub use crate::window::{Foot, ShellView, foot, main_window, overlay};
pub(crate) use crate::window::{active_view, main_active};
pub(crate) use controls::{
    current_view, enter_session, label_key, menu_shown, set_menu, set_menu_temporary, show_overview,
};
use controls::{
    hide_narrow_menu, menu_beside, shell, toggle_chat_alone, toggle_menu, toggle_panel,
};

fn register_hosts(cx: &mut App) {
    actions::set_gate(cx, |w, cx| actions::GateState {
        covered: window::covered(w, cx),
        tour: crate::tour::runs(w, cx),
        mission: pages::is_open(pages::MISSION, w, cx),
        file_tabs: pages::is_open(pages::FILE, w, cx)
            || repos::shown(w, cx).is_some_and(|(_, tab)| tab == "files"),
    });
    window::register_controls(cx, window::Controls { enter_session });
    dock::register_shell_host(
        cx,
        ShellHost {
            enter_session,
            active_view: |cx| {
                window::active_view(cx).map(|v| match v {
                    ShellView::Overview => HostView::Overview,
                    ShellView::Session => HostView::Session,
                    ShellView::Page => HostView::Other,
                })
            },
            main_window: window::main_window,
            show: |cx| {
                let shown = crate::owner::show(crate::owner::current_display(), cx);
                cx.spawn(async move |_| {
                    _ = shown.await;
                })
            },
        },
    );
    dock::register_close_policy(
        cx,
        ClosePolicy {
            quits_on_close: crate::owner::quits_on_close,
            stay_on_close: crate::owner::stay_on_close,
        },
    );
    dock::register_ask(cx, |asked, window, cx| {
        let sheet = window::confirm("closing", asked.title, asked.says, (asked.go, |_, _| ()));
        match asked.keep {
            Some(keep) => sheet.choose(keep, window, cx),
            None => sheet.answer(window, cx),
        }
    });
}

type Act = fn(&mut Window, &mut App);

/// Registers shell navigation actions before the window opens.
pub fn register(cx: &mut App) -> Vec<Registration> {
    register_hosts(cx);
    cx.on_window_closed(|cx, id| {
        if workspace::windows(cx).contains(&id) {
            cx.at_window(Some(id), dock::window_closed);
            workspace::closed(id, cx);
            Activity::global(cx).update(cx, |a, cx| a.window_closed(id, cx));
            popups::alerts::left(cx);
            controls::app_activation(false, cx);
            pages::window_closed(id, cx);
            window::window_closed(id, cx);
            if workspace::windows(cx).is_empty() {
                // Without a window all goes on as with one on screen.
                invalidate::set_visible(cx, true);
            }
            cx.refresh_windows();
        }
    })
    .detach();
    // The menu of macOS is there without a window too.
    cx.on_action(|run: &actions::Run, cx| match main_window(cx) {
        None if run.0 == "window.new" => popups::alerts::come_forward(None, |_| (), cx),
        _ => cx.propagate(),
    });
    popups::quick_look::register(cx);
    dock::register_strip_ends(
        cx,
        StripEnds {
            lead: |window, cx| {
                mission::chat_is_behind(window, cx).then(|| head::back_to_chat().into_any_element())
            },
            trail: |cx| dock::chat(cx).map(|_| head::wide(cx).into_any_element()),
        },
    );
    stubs::register(cx);
    menu::customize::bind_keys(cx);
    crate::search::register_mission_mark(cx, missions::mark_of);
    let view = |cx: &mut App, id: &str, run: Act| actions::register(cx, id, run);
    vec![
        view(cx, "panel.repositories", |w, cx| {
            pages::open(pages::REPOSITORIES, w, cx)
        }),
        view(cx, "panel.machines", |w, cx| {
            pages::open(pages::MACHINES, w, cx)
        }),
        view(cx, "panel.sessions", toggle_menu),
        view(cx, "menu.customize", menu::customize::start),
        actions::register_when(cx, "panel.rightRail", can_hide_panel, toggle_panel),
        actions::register_when(
            cx,
            "session.rename",
            |cx| {
                let w = Workspace::get(cx);
                w.session_id() != detached_core::sessions::MAIN && w.scope().is_connected()
            },
            missions::rename_current,
        ),
        view(cx, "session.chatOnly", toggle_chat_alone),
        view(cx, "window.new", new_window),
        view(cx, "session.next", |w, cx| missions::step(1, w, cx)),
        view(cx, "session.prev", |w, cx| missions::step(-1, w, cx)),
        actions::register_with_context(
            cx,
            "find.here",
            |window, cx| window.is_none_or(|w| kit::find::can_open(w, cx)),
            |window, cx| {
                if !window::covered(window, cx) {
                    kit::find::open(window, cx);
                }
            },
        ),
        actions::register(cx, "hints.open", |w, cx| {
            if cx.has_active_drag() || w.has_active_prompt() {
                return;
            }
            let Some(shell) = shell(w, cx) else {
                return;
            };
            let leave = !keymap::navigating(w)
                || w.context_stack()
                    .iter()
                    .any(|c| c.contains("Palette") || c.contains("Chooser"));
            shell.update(cx, |s, cx| {
                if leave {
                    w.focus(&s.focus, cx);
                }
                s.open_labels = true;
                cx.notify();
            });
        }),
    ]
}

const SIZE: Size<Pixels> = size(px(1400.), px(900.));
const MIN_SIZE: Size<Pixels> = size(px(800.), px(600.));

pub fn window_options(cx: &mut App) -> WindowOptions {
    let (bounds, display_id) = place::window_bounds(cx);
    WindowOptions {
        window_bounds: Some(bounds),
        display_id,
        window_min_size: Some(MIN_SIZE),
        titlebar: Some(TitlebarOptions {
            title: Some("Detached".into()),
            appears_transparent: true,
            traffic_light_position: Some(kit::frame::traffic_light_position()),
        }),
        // The title bar moves the window itself, as the kit's does.
        app_owns_titlebar_drag: true,
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some("com.w-devs.detached".into()),
        ..WindowOptions::default()
    }
}

/// Opens the windows that were open last and checks for an unshown crash report.
pub fn open(cx: &mut App) -> gpui_kit::Result<AnyWindowHandle> {
    let front = open_windows(cx)?;
    kernel::crash::check(cx).detach();
    Ok(front)
}

/// Opens the windows for a `--smoke` run without consuming a pending crash notice.
pub fn open_smoke(cx: &mut App) -> gpui_kit::Result<AnyWindowHandle> {
    open_windows(cx)
}

fn open_windows(cx: &mut App) -> gpui_kit::Result<AnyWindowHandle> {
    let last = workspace::last(cx);
    let front = open_one(cx)?;
    // One alone comes back to this computer.
    let [(_, first), rest @ ..] = &last[..] else {
        return Ok(front);
    };
    if rest.is_empty() {
        return Ok(front);
    }
    let away = |id: &Option<ScopeId>, cx: &mut App| repos::scope_of(id.as_ref()?, cx);
    if let Some(scope) = away(first, cx) {
        front.update(cx, |_, _, cx| {
            Workspace::global(cx).update(cx, |w, cx| w.open_scope(scope, cx));
        })?;
    }
    for (slot, id) in rest {
        let scope = away(id, cx);
        workspace::prepare(*slot, scope, cx);
        opened_or_given_up(cx);
    }
    front.update(cx, |_, window, _| window.activate_window())?;
    Ok(front)
}

/// Opens a window on the workspace that waits for one.
fn open_one(cx: &mut App) -> gpui_kit::Result<AnyWindowHandle> {
    appearance::init(cx);
    let options = window_options(cx);
    let (window, _) = gpui_kit::open_window(options, cx, |window, cx| {
        workspace::attach(window.window_handle().window_id(), cx);
        cx.new(|cx| Shell::new(window, cx))
    })?;
    Ok(window)
}

/// Opens one more window on `scope`, or on a workspace that no window has.
pub(crate) fn open_beside(scope: Option<Scope>, cx: &mut App) {
    // Deferred: it takes its place from the window in front, which may be in the middle of a click.
    cx.defer(move |cx| {
        workspace::prepare(workspace::free_slot(cx), scope, cx);
        if let Some(new) = opened_or_given_up(cx) {
            new.update(cx, |_, window, _| window.activate_window()).ok();
        }
    });
}

fn new_window(_: &mut Window, cx: &mut App) {
    let mut all = Settings::get(cx).workspaces.iter();
    if all.any(|w| Workspace::window_of(&ScopeId::local(w.id.clone()), cx).is_none()) {
        return open_beside(None, cx);
    }
    kernel::activity::say("Every workspace here has its window already", false, cx);
}

fn opened_or_given_up(cx: &mut App) -> Option<AnyWindowHandle> {
    let opened = open_one(cx);
    if let Err(e) = &opened {
        workspace::give_up(cx);
        kernel::activity::say(format!("The window did not open: {e}"), true, cx);
    }
    opened.ok()
}

pub fn start_waiting_alerts(cx: &mut App) {
    popups::alerts::start(cx);
}

pub fn dismiss_alerts(cx: &mut App) {
    popups::alerts::dismiss(cx);
}

pub struct Shell {
    labels: Labels,
    open_labels: bool,
    which_pending: bool,
    /// The page of the last frame.
    page: pages::Page,
    /// The page of a narrow window the menu is over.
    menu_over: Option<pages::Page>,
    /// Has the keyboard while the menu is arranged.
    customizing: Option<FocusHandle>,
    renaming: Option<missions::Renaming>,
    /// The mission at hand and its place in the menu's list.
    held: Option<(String, u8)>,
    content: Option<Entity<view::Content>>,
    /// The window's name in the lists of the system.
    title: String,
    /// What stands beside the repositories in the mission's head.
    head: Vec<AnyView>,
    branches: Vec<AnyView>,
    center: Vec<AnyView>,
    right: Vec<AnyView>,
    beside_machine: Vec<AnyView>,
    overlays: Vec<AnyView>,
    review_bases: HashMap<EntityId, Interest<detached_core::api::SessionBase>>,
    plugins: (kernel::calls::ScopeId, Interest<Vec<Plugin>>),
    quota: Interest<Snapshot>,
    _runs: Entity<crate::forge::Runs>,
    tasks: Interest<kernel::workset::tasks::Tasks>,
    history_places: std::collections::BTreeMap<String, Vec<String>>,
    chat_history: Vec<Interest<kernel::calls::ArchiveHistory>>,
    plugin_tabs: Vec<Registration>,
    plugin_keys: Vec<(String, String)>,
    observed: HashMap<EntityId, Subscription>,
    jobs: Entity<jobs::Jobs>,
    notices: Entity<Notices>,
    focus: FocusHandle,
    blocked: bool,
    /// Whether labels are over the controls.
    hinting: bool,
    /// Whether its mission is on screen, and whether its chat is.
    sight: (bool, bool),
    synced: Option<()>,
    _place: Entity<place::Keeper>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    fn invalidate_all(&mut self) {
        self.synced = None;
    }

    fn follow_workspace(&mut self, e: &Event, window: &mut Window, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        match e {
            Event::Shown {
                scope,
                session,
                doc,
                keep,
            } => {
                let is_here = {
                    let (scope, session) = (scope.clone(), session.clone());
                    move |w: View| *w.scope_id() == scope && w.session_id() == session
                };
                if !is_here(w) {
                    return;
                }
                let (doc, keep) = (doc.as_ref().clone(), *keep);
                window.defer(cx, move |window, cx| {
                    if is_here(Workspace::get(cx)) {
                        dock::open_doc(doc, keep, window, cx);
                    }
                });
            }
            Event::SessionChanged | Event::SessionBack | Event::SessionGone => {
                let gone_on = matches!(e, Event::SessionBack) && pages::gone_on(window, cx);
                let main = w.session_id() == detached_core::sessions::MAIN;
                if matches!(e, Event::SessionGone) {
                    if pages::is_open(pages::MISSION, window, cx) {
                        pages::open(pages::TODAY, window, cx);
                    }
                // A repository's page is one of the main checkouts.
                } else if !gone_on && (!main || !pages::is_open(pages::REPOSITORY, window, cx)) {
                    pages::open(pages::MISSION, window, cx);
                }
                crate::sessions::sync_answer(Some(&pages::current(window, cx)), cx);
                self.save_name(window, cx);
                dock::commit_rename(window, cx);
                self.invalidate_all();
                window.defer(cx, crate::sessions::restore);
                crate::sessions::talk(window, cx);
            }
            Event::Switched => {
                pages::reset(w.repos().to_vec(), window, cx);
                crate::sessions::sync_answer(None, cx);
                self.save_name(window, cx);
                dock::commit_rename(window, cx);
                self.invalidate_all();
                window.defer(cx, dock::restore);
                crate::sessions::talk(window, cx);
            }
            Event::Raised => window.activate_window(),
            Event::Homeless => dock::close_window(window, cx),
            Event::Changed(_) | Event::Status(_) => {
                self.invalidate_all();
                cx.notify();
            }
        }
    }

    fn follow_activation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.is_window_active() {
            if self.labels.clear() {
                window.refresh();
            }
            popups::alerts::left(cx);
            return controls::app_activation(false, cx);
        }
        if workspace::came_forward(window.window_handle().window_id(), cx) {
            cx.refresh_windows();
        }
        controls::app_activation(true, cx);
        popups::alerts::came(cx);
        cx.defer(dock::sync_chat_visibility);
    }

    fn subscriptions(window: &mut Window, cx: &mut Context<Self>) -> Vec<Subscription> {
        let workspace = Workspace::global(cx);
        let hosts = crate::remote::Hosts::global(cx);
        vec![
            // The app's chords need focus inside the shell's key context.
            cx.on_focus_lost(window, |this, window, cx| window.focus(&this.focus, cx)),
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
                window.defer(cx, catch_up);
                cx.notify();
            }),
            cx.observe_global_in::<Shells>(window, |_, window, cx| window.defer(cx, catch_up)),
            cx.observe(&Activity::global(cx), |_, _, cx| cx.notify()),
            cx.observe(&Update::global(cx), |_, _, cx| cx.notify()),
            cx.observe(&Waiting::global(cx), |_, _, cx| cx.notify()),
            cx.observe(&hosts, |this, _, cx| {
                this.invalidate_all();
                cx.notify();
            }),
            cx.observe(&Settings::global(cx), |this, _, cx| {
                this.invalidate_all();
                cx.notify();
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
            cx.observe_in(&workspace, window, |_, _, w, cx| w.defer(cx, keep_of_ended)),
            cx.subscribe_in(&workspace, window, |this, _, e, window, cx| {
                this.follow_workspace(e, window, cx);
            }),
            cx.observe_window_bounds(window, |this, _, _| _ = this.labels.clear()),
            cx.observe_window_appearance(window, |_, w, cx| appearance::follow(w, cx)),
            cx.observe_window_activation(window, Self::follow_activation),
            cx.observe_window_visibility(window, |_, v, _, cx| {
                dock::set_visible(v.is_visible(), cx);
            }),
        ]
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::owner::clear_stay(cx);
        crate::appearance::init(cx);
        appearance::follow(window, cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        controls::set_app_active(window.is_window_active(), cx);
        popups::alerts::came(cx);
        dock::new_window(window, cx);
        let scope = Workspace::get(cx).scope().clone();
        let plugins_interest = Interest::observe_view(
            kernel::plugins::list(cx, scope.clone()),
            true,
            |this: &mut Self, _| this.synced = None,
            cx,
        );
        let quota = Interest::shared_view(session::limits::get(cx, scope.clone()), cx);
        let tasks = Interest::shared_view(kernel::workset::tasks::get(cx, scope.clone()), cx);
        let subscriptions = Self::subscriptions(window, cx);
        window::set_active_view(ShellView::Overview, cx);
        let mut slots = window::slots(cx);
        slots.foot.sort_by_key(|(_, order, _)| *order);
        let mut bar = |slot| {
            let views = slots.foot.iter().filter(|(s, ..)| *s == slot);
            views.map(|(.., view)| view(window, cx)).collect()
        };
        Shell {
            labels: Labels::default(),
            open_labels: false,
            which_pending: false,
            page: pages::Page::new(pages::TODAY),
            menu_over: None,
            customizing: None,
            renaming: None,
            held: None,
            content: None,
            title: String::new(),
            head: bar(Foot::Head),
            branches: bar(Foot::Branch),
            center: bar(Foot::Center),
            right: bar(Foot::Right),
            beside_machine: bar(Foot::Machine),
            overlays: slots.overlays.iter().map(|view| view(window, cx)).collect(),
            review_bases: HashMap::new(),
            plugins: (scope.id().clone(), plugins_interest),
            quota,
            _runs: crate::forge::watch_runs(cx),
            tasks,
            history_places: Default::default(),
            chat_history: vec![],
            plugin_tabs: vec![],
            plugin_keys: vec![],
            observed: HashMap::new(),
            jobs: jobs::jobs(cx),
            notices: cx.new(Notices::new),
            focus,
            blocked: false,
            hinting: false,
            sight: Default::default(),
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
        act(cx, w, |window, cx| {
            window.press("secondary-shift-space", cx)
        });
        act(cx, w, |window, cx| window.press("a", cx));
        let page = act(cx, w, |window, cx| pages::current(window, cx).id);
        assert_eq!(page, pages::HISTORY);
    }

    #[gpui_kit::test]
    fn a_failure_copies_its_full_text_and_stays_until_closed(cx: &mut TestAppContext) {
        let (_dir, w) = open_shell(cx);
        let full = format!(
            "Could not update the checkout: {}",
            "Git detail. ".repeat(40)
        );
        activity(cx, |a, cx| a.say(full.clone(), true, cx));
        activity(cx, |a, cx| a.say("Copied", false, cx));
        activity(cx, |a, cx| a.say("Fetched 3 of 3 repositories", false, cx));
        cx.executor().advance_clock(Duration::from_secs(20));
        cx.run_until_parked();
        let left = activity(cx, |a, _| a.notices.clone());
        assert_eq!(left.len(), 1, "an ordinary message leaves by itself");
        assert_eq!(left[0].title, full);
        let notice = ElementId::from(("notice", left[0].id as usize));
        act(cx, w, |window, cx| {
            window.render_frame(cx);
            window.within(notice.clone()).click("copy", cx)
        });
        let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(copied, Some(full));
        act(cx, w, |window, cx| window.within(notice).click("close", cx));
        assert!(activity(cx, |a, _| a.notices.is_empty()));
    }

    #[gpui_kit::test]
    fn a_notice_goes_on_close(cx: &mut TestAppContext) {
        let (_dir, w) = open_shell(cx);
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
    fn a_running_op_shows_in_the_menu_until_stopped(cx: &mut TestAppContext) {
        let (_dir, w) = open_shell(cx);
        let task = activity(cx, |s, cx| {
            s.run_op(
                "/r",
                "Fetch",
                |core, id, progress| {
                    progress("Receiving objects");
                    core.op(id, |cancel| {
                        detached_core::testutil::eventually("the stop comes", || {
                            cancel.load(std::sync::atomic::Ordering::Relaxed)
                        });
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

    #[gpui_kit::test]
    fn the_menu_shows_only_the_work_of_its_own_workspace(cx: &mut TestAppContext) {
        let (_dir, w) = open_shell(cx);
        let (hold, held) = std::sync::mpsc::channel::<()>();
        let task = activity(cx, |s, cx| {
            s.run_op("/r", "Fetch", move |_, _, _| _ = held.recv(), cx)
        });
        let id = activity(cx, |s, _| s.ops[0].id) as usize;
        let shown = |cx: &mut TestAppContext| {
            act(cx, w, |window, cx| {
                window.render_frame(cx);
                window.try_find(("op", id)).is_some_and(|op| op.visible())
            })
        };
        assert!(shown(cx));
        let ws = cx.update(|cx| kernel::core(cx).save_workspace("Other".into(), None));
        let ws = ws.unwrap();
        cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(ws.clone(), cx)));
        kernel::wait_until(cx, |cx| Workspace::get(cx).scope().id().workspace == ws);
        assert!(!shown(cx));
        drop(hold);
        cx.foreground_executor().block_test(task);
    }

    #[gpui_kit::test]
    fn traffic_light_position_follows_saved_and_changed_text_size(cx: &mut TestAppContext) {
        let Sandbox { dir, state } = Sandbox::new();
        state.change_text_size(|_| 130).unwrap();
        let text_size = state.get_settings().text_size();
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            actions::init(cx);
            ui_state::init(dir.path(), cx);
            appearance::seed_text_size(text_size, cx);
            keymap::bind(&BTreeMap::new(), cx);
            kernel::init(Arc::new(state), cx);
            crate::register(cx);
        });
        let w = cx.update(open).unwrap();
        let at_130 = cx.update(|cx| {
            window_options(cx)
                .titlebar
                .and_then(|t| t.traffic_light_position)
        });
        assert_eq!(at_130, Some(kit::frame::traffic_light_position()));
        assert_eq!(
            at_130.unwrap().y + kit::tokens::window::LIGHTS_CENTER,
            kit::frame::top_line_center()
        );
        assert!(at_130.unwrap().y > px(15.));

        act(cx, w, |window, cx| {
            actions::dispatch(window, cx, "text.reset");
        });
        let start = Instant::now();
        while cx.read(|cx| (kit::theme(cx).text - kit::tokens::BODY).abs() > 0.01) {
            assert!(
                start.elapsed() < detached_core::testutil::scaled(Duration::from_secs(10)),
                "text size did not update"
            );
            let tick = cx.executor().timer(Duration::from_millis(10));
            cx.foreground_executor().block_test(tick);
        }
        let at_100 = cx.update(|cx| {
            window_options(cx)
                .titlebar
                .and_then(|t| t.traffic_light_position)
        });
        assert_eq!(at_100, Some(kit::frame::traffic_light_position()));
        assert!(at_100.unwrap().y < at_130.unwrap().y);
    }
}
