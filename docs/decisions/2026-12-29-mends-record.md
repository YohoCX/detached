# Council pause and brief state, and mission task transitions

2026-12-29, mends for Council pause and prompt lifecycles and mission task scheduling, delivery, and questions.

## Offline state stays separate from an owner pause

A short network outage overwrote a budget, extra-usage, or three-waits pause, and returning online resumed the
Council past its budget without Go on. Late probe, quote-check, and pinned-tree callbacks also mutated an ended run.

Decided: track whether the network owns the standing pause in `Council::offline_paused`, leave an existing pause
reason intact when going offline, and on return call `resume` only when `offline_paused` is set or a rate-limit timer
expired while offline. Guard async callbacks (`failed`, `reprobe`, limit reset, quote check, pinned-tree read) on
`Phase::Running`, and keep `OutOfExtraUsage` from overwriting a held owner pause.

Why: one `state.paused` reason stays enough for the record once `offline_paused` and `until` decide whether a pause
lifts by itself, keeping the event format unchanged.

Rejected: replacing `state.paused` with a multi-cause record enum (changes persisted events and mirrors without need);
lifting every pause on network return (spends past the budget).

Holds it: `Council::failed`, `Council::tick`, and `Council::resume` in `crates/kernel/src/council/live/health.rs`,
with phase guards in `participant.rs` and `stages.rs`.
Watched by: `council::tests::a_short_outage_does_not_lift_a_budget_pause_and_lifts_an_expired_limit_wait` and
`council::tests::a_late_reachability_probe_does_not_mutate_an_ended_council`.

To look at: if `OutOfExtraUsage` arrives while `offline` is set and `offline_paused` was true, `pause()` leaves
`told_paused` false while offline, so an agent asker gets no pause notice; the owner's pause still holds once online.

## A participant receives its brief once and records its lenses

Closing an unprompted idle session under a tight cap left `sid` set, so reopening sent `CONTINUE` without a brief.
Resuming after a rate limit or extra-usage pause cleared `prompted` with `resumed` false and sent the full brief a
second time. `ParticipantStarted` also wrote empty lenses, leaving per-lens token stats at zero.

Decided: replace `Live::resumed` with `Live::briefed`, set once the first prompt goes out. `open()` resumes only a
briefed session without `restart`, clears `sid` otherwise, and writes the seat's role lenses via `seat_lenses`.

Why: whether a session has already received its assignment is the single fact both `open()` and `prompt_text()` need.

Rejected: a multi-variant brief enum or reading transcripts from disk (more state than one flag beside `restart`).

Holds it: `Council::open`, `Council::watch`, `Council::prompt_text`, and `seat_lenses` in
`crates/kernel/src/council/live/participant.rs`.
Watched by: `council::tests::a_resumed_participant_gets_its_brief_once_and_records_its_lenses`.

To look at: six existing rate-limit and extra-usage tests in `council/tests.rs` and `council/tests/launch.rs` relied
on the repeated brief and got `fake-resume:` mock scripts (all assertions unchanged).

## Claiming a task clears Start now and retires a checkout from another repository

Stopping, archiving, or deleting a Start now task immediately restarted it because `at_once` stayed true. Moving a
task to another repository kept opening the old repository's worktree until delivery failed on an unknown commit.

Decided: clear `task.at_once` in `tasks::claim`, `Run::pause`, and `Run::stuck`. When `claim` sees `run.home` differs
from the new member checkout (canonical path) and still exists or matches another member, retire the old `Run` into
`list.over`, clear `task.by`, and start a fresh `Run` preserving `notes` and `tries`.

Why: clearing `at_once` on entry into `Now` lets Start now pass a paused list once without fighting Stop or Archive.
Checking whether `run.home` exists or matches a member keeps a run when a workspace folder moves while retiring a
changed repository and keeping unmerged work on its branch.

Rejected: retiring `run` in `edit::define` (runs before member resolution); retiring on any path mismatch (loses work
when a mission folder moves).

Holds it: `tasks::claim` in `crates/core/src/sessions/tasks/claim.rs`.
Watched by: `sessions::tasks::tests::a_started_task_does_not_restart_past_a_pause`,
`session::plan::tests::a_start_now_task_stops_and_archives_cleanly`, and
`sessions::tasks::tests::a_task_moved_to_another_repository_opens_a_fresh_worktree`.

To look at: if the old repository was removed and its checkout deleted before reassigning the task to another
repository, `run.home` neither exists nor matches a member, so the old worktree is not retired automatically.

## Worker questions wait on the owner without a lead and re-ask after Stop

A worker question in a leadless mission reached nobody and ran forever; stopping a task that had asked its lead
cleared `task.why`, so Go on left it resting silently.

Decided: in `Run::ask`, when `list.lead` is none, move the task to `State::Waiting` with `task.why = Some(question)`,
clear `run.question`, and end the run. When a lead exists and a resumed task has `run.question` with `task.why` none,
call `Run::ask` again to restore the reason and re-wake the lead.

Why: `State::Waiting` reuses Home attention, Mission "Waits for you", the Answer UI, `keep_awake`, and `at_work` from
one place.

Rejected: special-casing `State::Now` with `run.question` across attention, UI, and keep-awake code.

Holds it: `Run::ask` and `Run::execute` in `crates/kernel/src/session/plan/run.rs`.
Watched by: `session::plan::tests::a_question_in_a_mission_without_a_lead_waits_for_the_owner` and
`session::plan::tests::a_stopped_question_asks_the_lead_again_after_go_on`.

To look at: a leadless task saved before this change in `State::Now` with `run.question` moves to `State::Waiting` on
recovery and answers through `Edit::tell`.

## Delivery receipts count retries and wait out active Git operations

Go on after a failed check reset `attempts` to 0 and hit the cached failure receipt without re-running the check. An
active rebase in the mission checkout failed `join` as a worker error and looped five turns into Stuck.

Decided: add `Run::tries` (`serde(default)`), increment it in `edit::enter` when prior attempts or a report exist, and
name gate receipts `t{id}r{tries}a{attempts}s{sha}`. Return `Delivery::Blocked` in `tree::deliver` when
`status.in_progress` is set in the mission checkout.

Why: a monotonic retry counter forces a fresh check after Stuck while keeping crash idempotency within an attempt;
blocking delivery waits quietly until the Git operation ends.

Rejected: disabling receipt reuse on failure (re-runs checks after a crash mid-delivery); matching `on_branch` error
strings.

Holds it: `edit::enter` in `crates/core/src/sessions/tasks/edit.rs` and `tree::deliver` in
`crates/core/src/sessions/tasks/tree.rs`.
Watched by: `sessions::tasks::tests::a_retried_check_runs_again_and_a_rebase_in_the_mission_waits`.

To look at: `tree::open` (`crates/core/src/sessions/tasks/tree.rs:50`) still fails into Stuck if a Git operation is
already active in the mission checkout before a task's worktree is first created.

## Host chats own cut-off state
Background cut-off turns lost their warning on restart, and finished hibernated mirrors falsely showed cut-off.
Decided: store `Cut` (`Closed`/`Stop`) in host `Kept` and `chat::Snapshot`; drop view `cut`/`stop` (rejected: client
state). Holds: `cut_state` (`chat/kept/state.rs`). Watched: `answers` cut-off/remote tests, `restart::a_cut_off_*`.
To look at: 0.11.3 hosts omit `cut`, so mirrors stay quiet; shelving drops `Closed` and keeps `Stop`.

## Automatic continuations carry how and wake mode
Crash timers vanished on restart, and woken limit, retry, or crash turns resumed as normal `Continue` turns.
Decided: add `How` (`Limit`/`Retry`/`Crash` with timestamps) and `wake` to `GoesOn` (reading legacy `retries`); carry
`resume_wakes` in `take_over` and `ready` (rejected: in-memory `Instant`, uncapped restarts). Holds: `Chat::bring_back`,
`Session::restore_crash_restart`, `Session::take_over`. Watched: `restart::a_crashed_auto_*`, `restart::a_woken_turn_*`.
To look at: a woken turn that crashes after reading its inbox drops the wake rather than escalating to owner mode.

## Council keeps dropped verifier totals and logs notes
Dropped verifiers erased spent tokens and cost, and cross-model or sandbox-fallback notes vanished on reload.
Decided: move dropped verifier tokens/cost to `State::dropped_tokens`/`dropped_cost` (added in `tokens()` and `stats`),
and emit `Event::Note` for both warnings (rejected: keeping dropped rows in `participants`). Holds: `apply_findings`,
`Council::verify`, `Council::reprobe`. Watched: `record::tests::dropped_verifiers_*`, `council::tests::dropped_*`.
To look at: `stats` counts `dropped_tokens` under `By::Mode`, not per verifier model.

## Plugin schedules count from their last run
Daily schedules reset their full wait on each start and could never run when the app closed each evening.
Decided: save last-run times per `(scope, plugin, schedule)` in `ui_state`; wait `every` less elapsed, at least a
minute, including first run (rejected: full wait on first run). Holds: `plugins::schedules::first_wait`. Watched:
`plugins::tests::a_daily_schedule_counts_time_since_its_last_run_across_restarts`.
To look at: brand-new schedules run after one minute; cancelled runs do not update the saved timestamp.

## Item::Ask records lead answers and submitted question answers
Worker chats showed "You allowed" / "You said no to" for the lead's decision beside an extra note, and expanding
questions answered from Home, another window, or another machine showed blank answers.
Decided: add `by_lead`, `reason`, and `answers` (`serde(default)`, skipped when empty) to `Item::Ask`; set them in
`Session::answer_by_lead` (dropping the extra note) and `Session::answer_questions`; render lead wording and stored
answers in `kinds.rs` and `questions.rs` (falling back to local picks only on `Answer::Once`). Rejected: a separate
answer store or keeping extra notes. Holds: `Item::Ask` (`session.rs`), `Session::answer_by_lead`,
`Session::answer_questions`, `Kind::answered`, `ChatView::answered_questions`. Watched:
`resilience::a_lead_answer_records_by_lead_and_reason_without_an_extra_note`,
`chat::view::tests::resolved_asks_show_lead_decision_reason_and_stored_question_answers`,
`asks::questions_answered_on_home_keep_answers_and_blocked_council_says_why`.
To look at: `ChatView` keeps `self.picked` for in-progress edits; older hosts omit the new fields and fall back.

## Answers resolve by chat session and AskPicks handles multi, Enter, and offline
Answering a worker's ask in its own chat failed for two minutes while the lead decided; multi-select "In my own words"
could not uncheck, digits stalled on multi-select, Enter stayed in field one, and offline cards stayed editable.
Decided: let `ChatView::reply` resolve the run from `chat.sessions` and `waiting::ask_session` fall back to live
`session::all` while keeping the 2-minute delay off Home; in `AskPicks`, toggle multi-select own words off, track
`typing` via focus/blur so Enter advances to the next unanswered question, aim digits at single-choice questions first,
and pass `online` to `choices` (with matching guards in `questions.rs`). Rejected: putting worker asks into `Waiting`
immediately (would alert Home). Holds: `ChatView::reply` (`ask/review.rs`), `waiting::ask_session` (`waiting.rs`),
`AskPicks` (`ask/card.rs`). Watched:
`resilience::a_worker_ask_can_be_answered_from_its_own_chat_during_the_lead_handoff`,
`asks::a_worker_ask_is_answered_in_its_own_chat_during_lead_handoff`,
`asks::own_words_and_digits_work_across_multi_and_two_questions`.
To look at: `ChatView::refuse` keeps its "Refused by you" note for owner refusals.

## Withdrawn asks clear through AskGone and guard ordering
An ask withdrawn by Claude or resolved server-side by Codex stayed stuck in Waiting until turn end; slow safety
checks in `guard.rs` could also deliver an ask after `Ended`, leaving a zombie prompt.
Decided: add `Event::AskGone(String)` (by tool id), emitted by Claude on `control_cancel_request` and Codex on
`serverRequest/resolved`, handled once in `Session::ask_gone` (marks `Answer::Gone`, drops the reply without wire
echo, removes from `Waiting`); in `guard::guarded`, join any pending ask check before `Ended`, `Closed`, `Exited`,
or `AskGone`, and bound `asks::git` `ls-remote` checks to 3 s so `Stop` stays under `STOP_WAIT`. Rejected: refusing
asks on idle sessions (background agents ask while idle). Holds: `Event::AskGone` (`backend.rs`), `Client::cancel_ask`
(`claude/asks.rs`), `Live::notification` (`codex/session.rs`), `Session::ask_gone` (`session/asks.rs`),
`guard::guarded` (`session/guard.rs`). Watched: `claude::tests::a_cancelled_control_request_*`,
`codex::tests::server_request_resolved_*`, `owner_asks::terminal_and_cancel_events_*`,
`owner_asks::codex_server_request_resolved_*`, `asks::an_ask_the_agent_takes_back_leaves_the_chat_and_home`.
To look at: Claude's `control_cancel_request` frame format comes from its CLI protocol rather than this repo.

## Small ones
- Call `session::plan::look` from `workset::publish` for local unarchived missions so tasks waiting on a worktree or
  archived mission start when ready, with read-only early exits in `tasks::claim` and `tasks::idle_news`
  (`session::plan::tests::a_waiting_task_starts_once_its_worktree_is_ready_or_mission_resumes`).
- Add `Turn::Gone` in `plan::worker` when a starting task leaves `State::Now` so completing or removing it exits its
  run without pausing the list (`session::plan::tests::closing_a_starting_task_does_not_pause_the_list`).
- Make `List::idle` in `tasks/claim.rs` require no `Waiting`, `Stuck`, or `Next` tasks so `idle_news` never wakes the
  lead prematurely (`sessions::tasks::tests::idle_news_waits_while_tasks_are_waiting_stuck_or_blocked_in_next`).
- Pause lists with `Next` tasks led by stopped chats in `plan::halt` via `pause_led` (serialized on `claims`), even
  when no run is live (`session::plan::tests::stopping_the_lead_pauses_a_list_whose_tasks_wait_in_next`).
- Always carry `s.rules` in `Session::take_over` so per-session "Always allow" rules survive crash-restart and
  hibernation (`resilience::always_allow_rules_survive_crash_restart_and_hibernation`). To look at: persisting rules
  across app restart in `Kept` is left open for an owner choice.
- Format `council::launch::KIND` in `ask_input` with `council_lines` as whole text and show `COUNCIL_BLOCKED` as the
  card reason on Home (`format::tests::ask_input_formats_blocked_council_without_raw_json`,
  `asks::questions_answered_on_home_keep_answers_and_blocked_council_says_why`).
- Observe `Hosts` and `Workspace` in `AskWindow::open`, and have Escape call `AskPicks::leave_field` before closing
  the popup (`ask_window::tests::ask_window_notifies_*`, `asks::the_small_window_keeps_typing_on_escape_*`).
  `alerts.rs` already fires notifications with all main windows closed.
- Fail turns in `Council::watch` and `Fix::watch` when `Session::prompt` drops back to `State::Idle` without
  `Item::End` (`council::tests::a_prompt_failure_fails_the_participant_attempt_instead_of_stalling`,
  `council::tests::fixes::a_fix_fails_when_its_prompt_does_not_reach_the_agent`).
- Count `Item::PastTurn` as a completed turn in `Chat::cleared` and fall back to `Chat::commands_for` via shared
  `Chat::lists_clear` (also used by `transcript::session_stamp`) so `/clear` folds survive restart
  (`chat::tests::cleared_folds_past_turns_*`, `answers::what_came_before_a_clear_is_folded`).
- Persist paired-device `last_seen` timestamps in `devices/seen.rs` on disconnect (and merge on roster saves) without
  bumping `Stored::revision` (`remote::tests::peer_last_seen_persists_on_disconnect_without_bumping_revision`). To
  look at: an abrupt host crash while a peer is still connected does not run `peer_disconnected`.
- Update `State.last` in `council::record::State::apply` only while `ended` is none so post-end events do not grow
  round duration (`council::record::tests::events_after_run_ended_do_not_grow_duration`).
- Reset `l.last = now` for every running reviewer in `Council::resume` (`live/health.rs`) so prompted reviewers do not
  stall right after offline recovery
  (`council::tests::health::offline_recovery_resets_stall_clock_for_prompted_reviewer`).
- Call `self.schedule(cx)` in `Stage::Merge` (`live/stages.rs`) after adding the merge participant so multi-finding
  runs start merging at once (`council::tests::health::merge_stage_schedules_immediately_without_waiting_for_tick`).
- Call `freed(cx, &run.owner, false)` (waking other missions or poking councils) and `look_later` on task-run and
  `pass` disk errors in `session/plan.rs` and `plan/run.rs`
  (`session::plan::tests::a_disk_error_frees_other_missions_and_retries_later`). To look at: a persistent disk error
  retries every 20 s until cleared.
- Share `ask::always_words(rule, danger)` between `ChatView::permission` and `ask_card`, keeping `Rule` in `ask_item`
  and checking `said.always`, so danger and exact Always buttons match on every surface
  (`chat::view::tests::always_words_matches_rule_length_kind_and_danger`,
  `asks::a_dangerous_always_button_matches_across_chat_home_popup_and_lead`).
