# Windows, alerts, and the keyboard

2026-12-29

To look at: Linux and Windows still need the `person` run (`windows::`, `notices::`, `asks::`, `keys::`, taskbar
attention). Commits before merge were split from one tree; only the whole tree was built and tested.

## Away is app-wide, after a short beat

Switching windows tripped "While you were away"; leaving off Home missed absences; notices ran out behind other apps;
an ask arriving right before leaving was never told.
`Shell::follow_activation` and window close call `alerts::came` and `alerts::left`. `left` waits 300 ms (`LEAVES`),
then if `!main_active(cx)` sets `today::activated(false)`, `Activity::set_away(true)`, and calls `alerts::refresh`.
`alerts::refresh` separates `waiting` from `told` so an ask seen in front waits until leaving. Between two windows
neither is active for a beat, so one app-wide delay stops misfires everywhere.
Rejected: observing activation in `Today` (misses work off Home); per-window notice pause (expired while away).
Holds it: `alerts::came`, `alerts::left`, `alerts::refresh`, `Activity::is_paused`.
Tests: `person windows::one_is_away_when_no_window_is_in_front`,
`windows::an_ask_left_behind_is_told_once_and_not_between_two_windows`,
`notices::a_notice_waits_for_the_person_and_not_for_a_pointer_that_left`.
To look at: a window switch slower than 300 ms can still fire `left`; leaving for under 300 ms will not.

## System alerts go through one place and follow Settings

Toast OS alerts ignored Settings and did nothing on click; non-chat waits stayed silent with no window open; chat
alerts lingered or vanished after one of two asks; reconnects hid asks from an outage; failed or quiet Councils and
broken schedules hid in the log; waiting chats did not ask the taskbar for attention.
Every OS alert goes through `alerts::show`, keeping waiting keys per tag so a tag clears only when all its keys go or
a window comes forward (`alerts::dismiss`). `alerts::tell_notices` mirrors `Fail` under Needed/Done and `Ready` under
Done; clicks bring the notice's window forward. `alerts::refresh` notifies with no window open and silences only each
`Remote` entity's first snapshot (`known` by `(ScopeId, EntityId)`), so reconnects tell new asks once (`waiting.md`
updated). `notify_chat` calls `request_attention` for waiting chats too. Person-started Councils post a notice with
Open Council (`Fail`, or `Ready` when nothing was found; findings wait on Home). `output::finish_schedule` tells only
the first failure after a success and logs repeats. One registry keeps Settings, clicks, and dismissal aligned.
Rejected: per-window toast mirroring (duplicates, skips Settings); `snapshot_gen` baseline (hides outage asks);
notifying every repeat of a failing schedule (floods notices).
Holds it: `alerts::{show, refresh, tell_notices}`, `notify_chat`, `Council::emit`, `output::finish_schedule`.
Tests: `person windows::a_failure_told_by_the_system_leads_to_its_window`,
`machines::what_an_agent_asked_while_the_line_was_down_is_told_once`,
`council::a_council_one_began_tells_that_it_ended_wherever_one_is`,
`kernel plugins::tests::a_schedule_runs_on_the_clock_does_not_overlap_emits_notices_and_cancels_on_disable`.
To look at: no test for zero open windows, two asks under one chat alert, or taskbar attention (untracked in test
windows). A remote Council tells its end only on its machine. `ToastAction::Doc` now carries workspace and mission.

## What is seen follows every window and active front

Chats in a second window were marked hidden and slept; chats behind Settings or a wide panel counted as visible;
Council findings were marked read behind other apps.
`Shell::render` feeds `(on_mission && !settings, chat_shown)` to `dock::set_in_sight`. `dock::sync_chat_visibility`
gathers `(scope, session, repo, n)` across all windows for `chat::tabs::visibility`. `RunView::render` marks findings
read only when `window.is_window_active()`. Visibility now matches what a person actually sees.
Rejected: matching `(repo, n)` against `Workspace::get(cx)` alone (breaks two windows and shared repo paths).
Holds it: `dock::sync_visible`, `chat::tabs::visibility`, `Shell::render`, `RunView::render`.
Tests: `person windows::a_chat_in_a_second_window_does_not_sleep`, `agents::an_idle_agent_behind_the_settings_sleeps`,
`council::findings_nobody_has_seen_wait_at_home`.

## Window state stays in its own window

"Dismiss all" wiped unseen notices in other windows; closing a window or pushing a hovered card into "+N more" froze
timers app-wide; Settings search leaked across windows and "Installed agents" stayed on another host.
`Notices::render` dismisses only IDs shown there and calls `Activity::let_go` on cards behind "+N more".
`Activity.hints` is a `HashSet<WindowId>`, cleared with that window's pauses in `Activity::window_closed`.
`kit::patterns::seek` keys by `WindowId`; `Screen::show` clears `agent_target`. Per-window state stops leaks.
Rejected: global `Activity::dismiss_all`; one global hint bool; one app-wide `Sought` string.
Holds it: `Notices::render`, `Activity::let_go`, `Activity::window_closed`, `kit::patterns::seek`, `Screen::show`.
Tests: `person windows::dismiss_all_leaves_what_another_window_tells`,
`windows::a_notice_goes_by_itself_after_another_window_closed_under_its_letters`,
`kit patterns::setting::a_name_the_search_looks_for_is_marked`.
To look at: `Screen::show` clearing `agent_target` has no test; the view has no distinct text to check.

## A deleted remote workspace leaves every window

Deleting a host workspace open in another window left a ghost workspace, deleting the last skipped pruning, and
updating the showing window risked a two-window re-entrancy crash.
`HostRecord::link_workspaces` drops any link in `before` and missing from the host's new list even if open, keeping
only the primary link when empty so the machine stays reachable. `Workspace::remove_scope` sends the showing window
home via `update_showing` and `go_home` (switching workspace or closing via `Homeless`). The host's list rules once
reported, while an unlisted open scope still stays.
Rejected: keeping every open scope alive in `link_workspaces`; evacuating only the window that clicked Delete.
Holds it: `HostRecord::link_workspaces`, `Workspace::remove_scope`.
Tests: `person windows::a_window_leaves_a_workspace_that_its_machine_no_longer_has`.

## The keyboard goes only to what is in sight

Hiding or closing a terminal or tab, stepping Back/Forward, or closing inline forms and ask cards dropped focus to the
shell or to a chat hidden behind a wide panel.
`dock::place::focus_seen` is the fallback: chat only when `shown(cx).chat`, else `focus_panel`. `ToolSpec.keys` lets a
tool name its inner focus (Files gives the tree). `pages::step` calls `to_page`; `nav::travel` calls `focus_seen` on
`MISSION`. Inline editors (`Pane`, `Tasks`, `Processes`, `Thread`, `FixCard`, `Ports`) restore focus on close or save
and bind Escape; diff notes keep per-line drafts. `AskPicks` keeps its focus so chat asks return to the composer
(keeping digit keys) while Home stays on cards so a second Enter starts no mission. `AskWindow` already kept its keys.
Rejected: `chats::focus` as fallback (hits hidden chat); focusing Home's draft after an answer (started a mission);
adding a redundant `on_focus_lost` to `AskWindow`.
Holds it: `dock::place::focus_seen`, `ToolSpec.keys`, `pages::step`, `nav::travel`, `AskPicks`.
Tests: `person keys::back_and_a_closed_tab_leave_the_keyboard_in_what_one_sees`,
`asks::questions_are_answered_one_after_another`, `asks::enter_after_an_answer_on_home_begins_no_mission`,
`asks::the_keys_of_the_small_window_go_on_when_a_field_of_it_goes`, `processes::a_process_is_defined_run_and_deleted`,
`panel::changes_of_two_repositories_are_read_and_noted`, `panel::a_task_waits_until_agents_may_work_there`.
To look at: no tests for last chat tab, MR reply, Council fix, Ports, or keyboard worker ask; `pages::HISTORY` still
has no `pages::focuses` entry in `crates/app/src/sessions/mod.rs`.

## Overlays and menus keep focus through hold

Closing overlays opened over another dropped focus; hovering a searchable submenu stole search keys; entering or
leaving a short submenu left focus on the wrong level; Tab escaped the narrow rail.
`Add`, `Palette`, and `Find` let `kit::basis::hold` own focus and return; `Find` stays open under `Palette` and gets
focus back first. `Settings` and `TourOverlay` restore via `kit::basis::give_back`, walking `Gone` past dying
overlays. `Frame::render` adds `focus_trap("menu.trap", &focus)` and `Screen` clears `menu` when wide. `Opener::point`
stops focusing submenus on hover; `enter` and `leave` always call `focus_last`. One lifecycle stops focus loss.
Rejected: capturing focus after `window::sink`/`clear`; moving keyboard focus to a submenu on pointer hover.
Holds it: `kit::basis::hold`, `kit::basis::give_back`, `Frame::render`, `Opener::point`/`enter`/`leave`.
Tests: `person keys::what_lay_over_the_page_gives_the_keyboard_back`,
`kit frame::window::tab_stays_in_the_menu_over_the_page`,
`kit controls::menu::a_pointer_that_passes_leaves_the_keyboard_in_the_search`,
`kit controls::menu::the_keyboard_goes_into_a_short_menu_and_back_to_the_search`.
To look at: Tour focus return has no test; `Settings` and `TourOverlay` still keep `return_focus` instead of `hold`.

## Background work covers workspaces another computer looks at

Autofetch skipped local workspaces with no local window open while another computer subscribed to them.
`autofetch::open` unites `remote::subscribed(cx)` with open local windows so remote-served workspaces stay fresh.
Rejected: polling every configured workspace even when neither a local window nor a remote client looks at it.
Holds it: `autofetch::open`.
Tests: `kernel autofetch::tests::a_busy_tick_skips_and_auto_fetch_updates_the_current_workspace_quietly`.
To look at: left open — global plugin schedules still run in the first folder of the workspace last in front, shifting
between windows without resetting the clock (tested by
`global_schedules_follow_workspace_changes_and_quit_waits_for_running_children`); bind one to a workspace picked when
turned on (first until then). Also `calls::settings::edit` reloads merge requests on account change only for locally
open windows, not remote-served workspaces.

## Small ones

- Pinch to text size resets zoom in all windows (`appearance::set_pinch_text`; `person windows`).
- Dock reopen checks `workspace::windows(cx).is_empty()` so an ask popup does not block it (`main.rs`; no test).
- Folding a mission section or keeping a tool redraws all windows (`mission::set_folded`, `tab_bar`; no test).
- Read-only, historical, and Markdown preview tabs take focus (`FileView`/`LooseDocs::input_focus`; `person keys`).
- Form Fill anchors at its card (`Form::place`); Stop and Env keep form focus (`files::form`; `person forms`).
- New-mission agent choices hold at once across hosts and save in order (`kernel::chat::settings`; `kernel chat`).
To look at: in `files::form`, Up/Home/End still leak from Environment select and Result Cancel/Close has no test;
`tab.keep` redraws other windows without adding the kept tool to already-open missions there until refresh.
