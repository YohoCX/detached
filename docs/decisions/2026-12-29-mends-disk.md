# Surviving power cuts, broken files and half-written state

2026-12-29.

## Flush atomic writes before renaming

A power cut right after saving settings, drafts, messages or tasks could leave the new name pointing to empty
bytes. `store::persist_atomic` now calls `store::flush` (`sync_all`, with macOS `fsync` fallback, ignoring
`Unsupported` and `InvalidInput` on network mounts) before renaming. Plain `sync_all` matches the rest of the
app and added 2% to core tests and 6% to kernel tests (~6 ms a file vs ~1 ms with `F_BARRIERFSYNC`).
Rejected: macOS `F_BARRIERFSYNC` (weaker guarantee and another platform branch); syncing parent dirs on every
write. Rule: `core::store::persist_atomic`, `core::store::flush`. Test:
`a_file_that_knows_no_flush_is_still_saved` (network-mount fallback only; power cuts have no unit test).
To look at: flushing exposed an old work-limit race between missions and councils (`Council::schedule` now waits
while `session::plan::claiming` holds and is poked after); brief workers (`session::work::room`) and resting
tasks (`session::plan::run`) still take a place without waiting for `plan::claims`. `store::create` and
`update::replace_file` still rename without flushing.

## Move broken JSON aside at start, keep accounts.json closed

One torn or 0-byte state file wedged messages, chats, limits, work history, remote access, trust or turn
estimates until deleted by hand; mid-session breaks in `settings.json` or its `appearance` block were
overwritten without warning. At start before any store loads, `settings::set_aside_broken` moves unreadable JSON
in `data_dir`, workspace histories and `agent-trust.json` to `.bad[.N]` and posts a notice with Reveal.
`run_record::Store::read` skips unreadable turn records. `kernel::settings::refresh` compares the last reported
file problem and invalid blocks (now including `appearance`) on every reload, not only at start. `accounts.json`
stays closed so Connections shows the error. Unknown keys stay refused in `.detached` definitions and recipes.
Rejected: moving `accounts.json` aside at start (host startup notices do not reach a client, so accounts would
vanish silently); per-store recovery wrappers; dropping `deny_unknown_fields` on definitions and recipes (it is
documented). Rule: `core::settings::set_aside_broken`, `core::run_record::Store::read`,
`kernel::settings::refresh`. Tests: `what_a_power_cut_broke_is_told_of_and_the_work_goes_on`,
`a_record_that_cannot_be_read_hides_no_other`, `what_breaks_while_the_app_runs_is_told_of_once`.
To look at: files moved aside at start on a host are told of only on that host, never on a client, and
`accounts.json` stays uneditable until fixed by hand. Corrupt `made.json` (`asks/made.rs`) still blocks a
mission's asks, and `installed.json` (`adapters/verify.rs`) still falls back to empty without backup.

## Reset the env store only when its key is surely gone

After moving to a new computer, a missing credential-store key made `data/secrets` unreadable and blocked
creating, editing or deleting environments forever. Every write starts with `secrets::read_to_change`: only when
`TokenStore::is_gone` confirms the key is absent from an unlocked store (and no Linux host key file exists) does
it move `data/secrets` to `secrets.bad[.N]`, start empty and post a notice. Variable names stay in Settings; a
run with a missing value refuses and names the variable. A locked or refusing keychain leaves the file in place,
and a cached miss is re-checked.
Rejected: a separate reset button (recovery on the next edit also unblocks plugins and worktree cleanup);
resetting on any read error (would wipe secrets when the keychain is merely locked).
Rule: `core::secrets::read_to_change`, `TokenStore::is_gone`, `core::secrets::values_for`. Tests:
`a_store_whose_key_is_gone_is_put_aside_at_the_next_change`, `a_store_stays_while_its_key_may_come_back`,
`environments_begin_anew_when_their_key_is_gone`.
To look at: `SystemStore::is_gone` has no test against a real keychain, and `secrets.bad` is notified only on
the computer holding the store (editing environments on another machine shows no notice).

## Order two-step writes so a failed save loses nothing

Saving or removing environments, accounts, Jira accounts, shortcuts, work limits, read-only folders or shared
items used two writes or unlocked reads, dropping concurrent edits or losing secrets, tokens or trust on error.
`secrets::edit` (with `secrets::change` replacing unlocked `secrets::set`, and `layers` holding the lock) locks
Settings and `data/secrets` once, writes the union of old and new values before `settings.json`, then prunes or
rolls back; `repo_defaults::upgrade` no longer writes secrets. Accounts and Jira share
`accounts::store::with_token`, which restores the old token if either the token change or disk write fails.
`WorkLimit::save`, `AppState::add_folder_in` and `AppState::write_keymap_overrides` each write once; failed
keymap saves notify if Settings closed. `RepoStore::move_item` revokes old trust on success and restores target
trust on failure.
Rejected: storing profile names inside `data/secrets` (Settings reads names without touching the keychain);
separate rollback paths for Git and Jira tokens.
Rule: `core::secrets::edit`, `core::accounts::store::with_token`, `core::store::RepoStore::move_item`,
`AppState::write_keymap_overrides`. Tests: `a_value_is_not_changed_when_its_name_cannot_be_saved`,
`variables_set_at_once_are_all_kept`, `a_token_stays_when_its_account_cannot_be_saved`,
`an_account_whose_token_cannot_be_removed_stays`, `a_token_saved_by_half_is_taken_back`,
`an_account_that_cannot_be_removed_keeps_its_token`, `a_move_leaves_trust_only_where_the_item_is`,
`keys_that_could_not_be_saved_are_told_of_with_the_page_closed`.
To look at: `with_token` updates the keychain before writing disk, so a hard crash mid-remove can drop a token;
`accounts.json` still uses an in-process mutex instead of a file lock, and `SystemStore::get` caches tokens and
holds its mutex across OS prompts. Single-write keymap saves have no test of their own.

## Serialize app saves on one queue that quit waits for

Quitting right after pasting a picture, sending an inbox message, logging an error or hitting a transient
`ui.json` failure dropped attachments, queued writes or log rows, or let an older save overwrite a newer one.
`kernel::blocking::save` runs app-file writes in order on one thread whose quit hook waits up to 20 s. Draft and
queued attachment copies (not arbitrary-size path files), inbox writes, council record batches, keymap writes,
debounced `ui.json` writes and PTY renames use it. `inbox::store::commit` clears its deferred flag with each
full write so quit writes nothing older over it. `ui_state::flush` always retries while `on_disk < version`, and
the first debounced `ui.json` failure posts a notice. App logs share `core::logger`'s single writer thread
(`logger::end` flushes at quit), and `Activity::clear_log` sets `loaded = true` so a late boot load is dropped.
Rejected: separate quit barriers per store; only logging `ui.json` failures without notifying the person.
Rule: `kernel::blocking::save`, `kernel::ui_state::flush`, `kernel::inbox::store::commit`, `core::logger::end`,
`Activity::clear_log`. Tests: `saves_go_in_order_and_the_quit_waits_for_them`,
`a_picture_pasted_right_before_the_quit_is_kept`, `the_quit_puts_no_older_list_over_a_newer_one`,
`a_write_that_failed_is_told_of_and_made_at_the_quit`.
To look at: council events queued while a batch is already flushing are not saved on quit; `ui_state::flush`
writes and flushes `ui.json` on the UI thread at quit; `session::plan` saves a task list as done before sending
the lead's wake message, so quitting between the two never wakes the lead. Logger and `clear_log` fixes have no
new tests of their own.

## Drop unusable macOS update journals and commit before relaunch

A damaged or stale `.Detached.app.update.json` (such as after a manual reinstall) made startup exit with no
window forever, and relaunching before saving `committed = true` could silently roll back a finished update.
`update::mac::recover` drops any journal that cannot roll back (and its named stage) and logs a warning;
`main::claim` logs recovery errors and starts the app. `update::mac::apply` writes `committed = true` before
`relaunch` and keeps `relaunch` outside the rollback block.
Rejected: exiting on journal errors; rolling back a committed swap when relaunch fails.
Rule: `core::update::mac::recover`, `core::update::mac::apply`, `app::main::claim`. Test:
`a_journal_that_no_rollback_can_use_is_dropped`.
To look at: `main::claim`'s log-and-continue path and `mac::apply`'s commit-before-relaunch order have no tests.

## Raise the rollout line cap to 32 MB and skip longer lines

Attaching two valid large screenshots pushed a Codex or ACP rollout line past the old 8 MB cap, failing the
whole transcript and hiding the chat from History. `jsonl::records` now uses `proc::MAX_LINE` (32 MB, matching
agent pipes) and skips longer lines with `skip_until(b'\n')` instead of aborting, as malformed lines are skipped.
Rejected: failing the chat on an oversized line (the old Codex 8 MB error test was reversed, and that case left
`archive_scans_both_folders_and_reports_bad_rollouts_once`); adding a synthetic placeholder row in the reader.
Rule: `core::jsonl::records`. Tests: `a_line_too_long_is_passed_over`,
`a_message_too_long_to_read_hides_neither_its_chat_nor_the_rest_of_it`.
To look at: `claude::history::ends` still reads only the first and last 64 KB (`WINDOW`), so a single Claude
turn with a large screenshot can still be split and hidden from History.

## Small ones

- Stop plugin daemons before moving or removing their folder (`plugins::replace_from`, `plugins::remove`).
- Bound `events.jsonl` lines with `\n` and read raw bytes so torn lines cost only themselves (`council::record`).
- Write PTY `info.json` via `store::atomic`, rename broker first, and save via `blocking::save` (`pty::broker`).
- Verify Jira address or email edits with the stored token when no new token is given (`jira::sign_in`).
- Keep `report.json` duration and tokens on revmux import when `manifest.json` has zero (`council::import`).
- Left as is: split adapter catalog writes (new format costs too much) and merging pre-0.6.0 `panels` folders.
To look at: plugin stop-before-move was seen red on macOS, not tried on real Windows, and a mid-swap crash
still leaves `.update-*` folders unrecovered; PTY `info.json` atomic writes have no new torn-write test.
