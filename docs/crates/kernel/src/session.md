---
checked: 2026-12-25
covers:
  - crates/kernel/src/session.rs
  - crates/kernel/src/session/probe.rs
  - crates/kernel/src/session/transcript.rs
  - crates/kernel/src/clock.rs
---
# kernel::session

## Purpose
`Session` is one live agent conversation on its provider's backend (`core::backend`), as a GPUI
entity: start or resume, prompt, stream into `items`, permissions, cancel and end, with a trust
check and worktree snapshots around each turn. Callers: `kernel::chat` (a chat is a chain of
sessions, see [chat](../../app/src/chat.md)), Council, `work` and `plan` workers, `inbox`
wakes, and `remote`, which mirrors sessions to clients. Callees: `core::backend` through
`backend_for`, `core::trust`, `core::api` snapshots, `core::host` tools, `core::chat_index`,
`core::run_record` ([turn records](../../core/src/run_record.md)). Siblings:
[work](session/work.md), [plan](session/plan.md), [resources](session/resources.md),
[limits](../../core/src/limits.md). `probe` fills the pickers' cache before any chat starts;
`transcript` sends `items` to mirrors as deltas.

## Public API
- `Session::open(spec, past, cx)`, `open_in_workset`, `open_as` (a Council seat): starts, or resumes `past`, with the kind's host tools.
- `Session::past(spec, id, cx)`: a passive session, ended, holding the transcript read from disk, on the backend the settings configure for its provider.
- `prompt`, `prompt_parts`: send now when idle, else queue (`queue`).
- `queue_shown`: the queued messages by key, a mirror's from its host's snapshot (`queue_keys`, which an older
  host does not send). `edit_queue(key, QueueEdit)` edits, moves, removes, restores or sends one now;
  `ChatAction::Queue` asks the host for the same.
- `cancel` stops the turn and returns the queue to `returned`; `end` closes; `cancel_and_end`
  closes once the cancelled turn has listed its changes.
- `answer(id, Answer)`, `answer_questions(id, answers)`, `ask_rule(id)`: permission asks.
- `set(Setting)`: model, effort or mode; deferred while starting or in woken turns.
- `restore(id, RestoreAction)`: plan, confirm or cancel going back to before a `Changes` item; prompts wait meanwhile.
- State reads: `busy`, `is_working`, `quiet`, `is_waiting`, `is_passive`, `is_mirror`,
  `is_worker`, `restart_due`, `wake_requested`, `option`, `configured_mode`, `limits_settled`.
- `summary` holds what the lists say of an agent, without its words; a list follows it with
  `observe_summary` and so stands still while the agent writes.
- `turn_at`, `turn_metrics`, `last_run`: the running turn and the last record. A turn the agent
  begins itself (`Update::TurnBegan`, on a task notification) is `Running` with an `ActiveTurn`
  without start snapshots, so actions, Stop, queue, wakes and the `Item::End` work as in a
  prompted turn ([decision](../../../decisions/2026-12-11-self-started-turns.md)).
- `set_visible` drives hibernation; `take_over(previous)` carries a wake, restarts, queue, cut
  turn, the message that was not heard (`given`) and how full the context is into the session that goes on. The chat index keeps the last for a restart.
- `append_transcript`, `discard_replayed`: rows added after a terminal handoff; drop replayed history.
- `reserve_terminal(id)`, `release_terminal(id)`: hold a conversation for a CLI tab.
- `all(cx)`: live sessions. `State`, `End`, `Answer`, `Back`, `Item`, `PromptState`, `Seat`.
- History: `past(spec)`, `past_of`, `scoped_past` (resources on
  `On::ChatHistory`, `history_policy` fresh for 60 s), `transcript`, `owned`, `archive`, `delete`.
- `probe::start(cx)` at launch, `probe::start_provider` from the Agents page.

## Flow
1. `open_with` (session.rs:989) sets `who.can` by role (worker, step, session chat), holds the
   repos in `Workspace`, wires `host_tools` (session.rs:409) and calls `start`.
2. `start` (session.rs:1192) queues behind an id that is open, loading or reserved by a terminal
   (`Sessions.waiting`, woken by `wake` on `Closed`/`Exited`). On the blocking pool it checks
   `access` (trust fingerprints, session repos) and opens or resumes the backend.
3. Backend events go through one channel to the UI thread, batched per `FRAME` (session.rs:366);
   `deliver` keeps `Sessions.open` in step. Limits are saved and a new chat's owner indexed there.
4. `started` stores the backend session and spawns the trust recheck loop (session.rs:1325), fed by
   `trust::watch` and `Update::Trust`.
5. `Opened` then `ready` (session.rs:1418): idle, picked settings applied, then a limit wait, the
   first queued prompt, a crash's `CONTINUE`, or a due wake.
6. `submit` (session.rs:1639) pushes `User`/`Attached`; `begin` re-checks access and snapshots each
   repo off-thread; `send` closes with `End::Trust` if access moved, else `prompted` sends it.
7. Updates fold into `items` by `record` (session.rs:3075): chunks append until a `Break`, tools
   update in place through the `tools` index.
8. `turn_ended` (session.rs:2546): saves the run record, pushes `End`, then off-thread snapshots
   again and inserts `Changes` and `Docs` before `End`, re-hashes trust, and goes `Idle` with
   `next_turn` (queue, then a due wake).
9. `wake` (session.rs:1680) spends the inbox budget, sets `wake_mode` with an acked setting
   (10 s, one retry), then runs `inbox::WAKE`; `unwake` restores the owner's mode and picks. See
   [inbox](inbox.md).
10. Crash (`Exited`): unattended chats and `work` workers `restart_later` (session.rs:1585); the
    chat opens a new session and calls `take_over`. A limit failure waits with `wait_for_reset`,
    on the wall clock (`clock::until`), as GPUI's timers stand still while the machine sleeps.
    A `Cause::Transient` failure (overloaded, 5xx, timeout, connection) of a chat, worker or step waits
    `RETRY_AFTER` (30 s, 2 min, 10 min) in `retry_later`, then sends `go_on`, or the wake again for a woken turn
    with an unread message, which also gives its cap count back; the fourth failure in a row stops with a note
    ([decision](../../../decisions/2026-12-11-retry-transient-failures.md)).
11. `close` (session.rs:2253) cancels a running turn, answers asks `Gone`, records an interrupted
    run, and returns or keeps the queue by `End`.
12. Remote: `Transcripts::chat` diffs each session's `items` against a per-owner baseline
    (transcript.rs:86); the client applies it with `Snapshot::project` / `project_items`
    (transcript.rs:134). See [remote](remote.md).
13. Probe (probe.rs:25): per shown provider, skip when the cached stamp (CLI version, plus adapter)
    matches and models exist; else open a chat in a temp dir, read `Opened`, drop it, save the cache.

## Gotchas
- One backend session per conversation id: a resume waits while another holds it open, loads it,
  or a terminal reserved it ([chat starts on send](../../../decisions/2026-11-24-chat-starts-on-send.md)).
- Trust: a moved trust file compares the settings' key (`Project::key`), not the fingerprint (`Access::settled`).
  Same key, or a key that is trusted now: the turn goes on and the snapshot takes the new
  state, at the turn's end too. New untrusted settings cancel and end with `End::Trust`, unless every
  moved file is in the backend's `blocks` or not loaded by the provider's `trust` globs; then the turn goes on with `TRUST_STALE` and its end
  ends the session, so the trust request comes before the next turn
  ([decision](../../../decisions/2026-12-10-trust-mid-turn.md)). The worker of a task follows the same rule;
  `Worker::Step` holds the key of its trusted settings.
- `End::Trust` and `End::Closed` keep the first receipt-less queued prompt as `unsent` for the next
  session; prompts with a receipt (remote) are marked `Returned` instead of moved to the composer.
- "Always" rules live on the host (`rules`), never sent to the agent, and are ignored in woken turns.
- In Auto or Full, `ask_action` allows host action cards at once with `Answer::Auto`
  ([decision](../../../decisions/2026-12-03-agents-in-auto-mode.md)). A woken turn runs in the
  owner's mode only if the agent reports it; otherwise Ask.
- An agent that drops to another mode gets a note; a task's worker then fails.
- The retry wait is `busy` (not `is_waiting`, which means a question for the owner). Stop, `close` and a typed
  prompt clear `retry_at`; the prompt runs at once, and `try_now` does not wait. Seats and non-chat kinds do not retry.
- The worker of a task runs in Full: `set` refuses another mode, and it does not restart itself.
- `unattended` excludes Council seats, non-chat kinds and the workers of tasks.
- `close` while `Starting` after `Opened` drops replayed rows except notes and errors.
- `limits` windows are this connection's only; cached limits never show
  ([decision](../../../decisions/2026-11-24-chat-starts-on-send.md)).
- Council turns keep `last_run` but save no run record.
- Mirrors (`is_mirror`) refuse every write and read the `mirrored_*` fields; their `entry_id` is the host's.
- `Transcript` equality is its revision; a delta whose base is not the mirror's revision is
  refused (`calls::invalid`) and the caller takes a fresh snapshot. `retain_seen` drops baselines of
  sessions not captured since the last call.
- Probe writes only a complete reading (models and commands) as `cli`; a partial one keeps the
  rest and is retried. An ACP agent gets 3 s for commands after `Opened`. A backend or adapter
  change during the probe discards it.
- `delete` is refused for chats Detached did not create and while a terminal holds them; a scratch
  chat waits up to 10 s for its agent to close, then removes its folder if no other chat uses it.

## Tests
- `crates/kernel/src/session/tests.rs`: `a_turn_streams_lists_what_it_changed_and_goes_back`,
  `cancel_ends_the_turn_even_before_its_prompt_went_out_and_answers_its_asks`,
  `hibernation_requires_thirty_quiet_minutes_off_screen`,
  `terminal_reserves_a_conversation_through_agent_teardown_and_cli_exit`,
  `a_trust_item_changed_mid_turn_ends_the_session_and_agents_md_does_not`,
  `always_allow_stays_a_host_rule`, `a_start_that_ends_during_replay_keeps_only_its_diagnostics`,
  `remote_chat_commands_race_by_ask_id_and_reject_an_old_restore`,
  `auto_mode_starts_a_worker_from_any_session_chat_and_ask_mode_waits`,
  `a_turn_that_changed_a_covered_file_says_which_doc_may_need_an_update`.
- `session/tests/resilience.rs`: `an_auto_chat_restarts_after_a_crash_keeps_its_queue_and_stops_after_three`,
  `an_auto_chat_waits_for_a_saved_limit_reset_then_goes_on`,
  `a_restart_preserves_a_quota_wait_and_group_stop_cancels_a_worker_backoff`,
  `a_turn_failed_by_an_overloaded_api_goes_on_by_itself_after_the_delay`,
  `a_fourth_failure_in_a_row_stops_the_retries_and_says_so`,
  `stop_cancels_the_wait_and_a_typed_prompt_replaces_the_retry`,
  `an_authentication_or_invalid_request_failure_is_not_retried`.
- `session/tests/claude.rs` (direct backend on the fake CLI):
  `prompts_given_during_a_turn_queue_and_go_one_turn_each_in_order`,
  `a_settings_change_mid_turn_is_blocked_until_the_turn_ends_and_one_between_turns_ends_unsent`,
  `remote_transcript_larger_than_one_frame_survives_attach_and_reconnect`.
  `session/tests/real.rs` runs your `claude` (`make agent-test`).
- `transcript.rs`: `short_appends_stay_small_as_the_transcript_grows`,
  `skipped_edit_requires_a_reset_that_preserves_old_rows`. `probe.rs`:
  `probes_claude_without_a_prompt_and_reuses_the_stamp`,
  `probes_the_codex_adapter_for_efforts_and_commands_without_a_prompt`.
- Run: `cargo test -p detached-kernel session`.
