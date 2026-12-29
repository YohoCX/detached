# Keeping what a person typed

2026-12-29. Unsaved words in files, chats, Home, reviews, tasks, Councils and settings survive crashes and failures.

To look at: Linux and Windows have not run clippy, core, kernel, app or `person` yet.
To look at: mission, workspace, sharing, trust, `plugins::change` and preset edits use `blocking::run` (quit skips).
To look at: three flakes also occur on `main` (quit during agent start drops old rows; `fake_acp` lacks `Go on`;
`a_failed_refresh_keeps_an_open_request_on_screen` briefly drops `README.md`).

## File drafts write while typing and mount on open

File edits lived only in memory until quit; unvisited tabs closed without asking; unseen finishes dropped drafts.
- `Code::keep_draft` saves via `blocking::save` 1 s after typing rests (`blocking::until_rest`, max 8 s), says an
  error once, and retries on the next edit; `Code::remove_draft` deletes any draft on save or discard.
- `dock::saved::show_drafts` mounts tabs with a disk draft on build (one unsaved path for close, quit, Finish);
  `finish::drafts::keep` sets `tab.kept` after save; `keep_of_ended` keeps live and unseen drafts with Open.
Rejected: saving only on quit (crashes lose work); a `has_draft` flag and `closing_unseen` on unmounted tabs
(duplicates unsaved/discard logic and hides the unsaved mark).
Holds it: `Code::keep_draft`, `dock::saved::show_drafts`, `sessions::finish::drafts::keep`, `keep_of_ended`.
Tests: `person::edits::what_is_not_saved_outlives_a_crash`, `a_file_not_looked_at_since_a_restart_is_asked_about`,
`person::finish::a_mission_finished_unseen_tells_what_was_not_saved`.
To look at: `dock::drafts::save_drafts` on quit and `let_go` only logs errors; `keep_of_ended` checks only the
active workspace; `show_drafts` mounts async, so a close racing disk read can still miss a draft.

## Chat words stay with their chat or wait on its shelf

Closing a new chat lost its draft; a gone folder deleted draft and queue; an ended remote chat leaked its draft and
outgoing rows; a host restart lost typed words; Finish closed chat tabs, hiding a second chat's draft.
- `ChatDocs::closing` keeps a new chat with a draft (`has_draft`) so New chat returns to it (`open::written`,
  `open::empty_there`). `kernel::chat::close` shelves draft and queue under the conversation id (`Chat::put_by`) so
  gone folders keep them and say so; `Kept::put_by` clears a cut-only blocking marker.
- `ChatView::leave` shelves or drops an ended remote chat's draft and `HostDrafts` slot. Across a host restart,
  `ChatView::follow_gone` keeps the box up, `hand_on_outdated` hands off before replacement, and `written_before`
  trusts disk text (`chat.kept`), so one shelf backs every exit. Enter while reconnecting or reading a file waits
  in `unsent`; Enter offline stays in the box and says so. Finish's `Job::Tabs` keeps chat tabs, as Archive does.
Rejected: prompting on closing a new chat (reopening is quieter); auto-sending offline Enter on reconnect (sends
stale prompts); keying `HostDrafts` by chat id (restarts give the same slot a new id).
Holds it: `ChatDocs::closing`, `chat::close`, `ChatView::leave`, `follow_gone`, `written_before`, `steps::execute`.
Tests: `person::chats::what_is_written_to_a_chat_whose_folder_is_gone_waits_for_the_folder`,
`what_is_written_in_a_new_chat_outlives_its_tab`, `what_is_written_over_an_ended_chat_goes_with_it`,
`person::composer::a_message_that_cannot_go_now_stays_in_the_box_and_one_is_told`,
`one_writes_on_and_sends_while_the_machine_of_a_chat_begins_anew`,
`person::issues::what_is_written_in_a_second_chat_outlives_a_finish`.
To look at: `what_is_written_over_an_ended_chat_goes_with_it` was not red on base (guard only). `history_edit`
still archives and closes before `session::delete`, touches only the last provider, and has no failing-delete test.

## Home keeps text and picks together and appends incoming work

An issue overwrote Home's draft; restarts forgot repos, agent, model and effort; switching machines emptied the box;
a slow start wiped text or an issue loaded meanwhile.
- `today::start::under` appends incoming text after a blank line. `Field::keep_picks` saves repos, agent, model and
  effort in `today.picks` beside `today.draft`, clearing picks when the draft empties or starts so a start stays
  whole. `Field::leave` moves non-empty text to the chosen machine's draft (leaving repos and branch) unless held
  in another window. `Field::start` disables typing while starting and strips only the sent prefix.
Rejected: asking before inserting an issue (too noisy); moving repos or branch across machines (machine-local);
merging `draft`, `branch` and `picks` into one key (drops saved keys on upgrade).
Holds it: `today::start::under`, `Field::keep_picks`, `Field::leave`, `Field::start`.
Tests: `person::issues::an_issue_goes_from_the_list_into_work`,
`person::home::half_a_task_waits_with_its_repositories`, `half_a_task_goes_along_to_another_machine`.
To look at: slow-start clear has no test; `Field::leave` moves text only (not model or effort) and skips if another
window holds the target; `an_app_begun_anew_asks_for_a_repository_and_an_agent` flaked once under load (not in 50).

## Diff notes, review drafts and task words persist on change; secret-bearing forms stay in memory

Navigating or refreshing wiped diff notes, merge request drafts, task answers, pipeline variables and process forms.
- Diff notes write into `Review` on each change (`Pane::write`) and Cancel puts `before` back. Merge request boxes
  persist via `forge::thread::Drafts` by scope, repo, number and role (no head SHA); GitHub hunks notify `DiffView`
  on load. Task fields persist via `Writing::keep` by scope, mission and task, so crashes and refreshes keep them.
- Pipeline run forms (`Pipelines::leave_run`) and process forms (`Processes::follow`) stash per `(scope, repo)` in
  memory only so variables and commands that may carry tokens never land on disk.
Rejected: flushing only on hide or navigation (crashes and refreshes drop drafts); head SHA in merge request keys
(force-pushes drop drafts); writing pipeline values or process commands to disk.
Holds it: `Pane::write`, `forge::thread::Drafts`, `Writing::keep`, `Pipelines::leave_run`, `Processes::follow`.
Tests: `person::panel::a_note_being_written_stays_on_its_line`,
`person::processes::a_form_waits_with_its_repository`, `person::tasks::words_for_a_task_stay_until_it_has_them`,
`person::reviews::words_on_a_request_wait_until_they_are_sent`,
`person::pipelines::a_form_for_another_repository_leaves_the_first_one_as_it_was`.
To look at: `Pipelines::open_run_for` calls `leave_run` only in `mount_run_form`, so picking a repo with no account
(`Ok(None)`) still sets `self.run = None` and drops the prior repo's form; loading/errored task lists look empty.

## Forms wait for confirmation and clear only unchanged text

Submitting tasks, mission renames, checks, dismissals and plugin text settings cleared or reverted fields before
writes confirmed; unlocked fields wiped text typed mid-save.
- `Tasks::save`, `Shell::save_name`, `Check::send`, `RunView::dispose` and `plugins::settings::Page::save_setting`
  keep text until `Ok` (disabling single-shot inputs); mission rename commits on blur and keeps old name if blank.
- Unlocked fields (review summary, hidden files, worktree branch) use `kit::controls::clear_if` so late completion
  clears only matching text.
Rejected: disabling every field during saves (`clear_if` lets a person type the next entry); an error on blank
mission rename (keeping the old name matches Cancel).
Holds it: `controls::clear_if`, `Tasks::save`, `Shell::save_name`, `Check::send`, `RunView::dispose`, `sync_texts`.
Tests: `person::settings::a_check_stays_in_its_field_until_its_machine_has_it`,
`person::tasks::words_for_a_task_stay_until_it_has_them`, `person::lists::a_mission_keeps_the_name_one_typed_and_left`,
`person::council::what_a_council_found_is_put_off_and_dismissed`.
To look at: `clear_if` and failed plugin saves have no tests; `RunView::reason_form` does not disable while
`dispose` runs; `Shell::close_name` focuses `self.focus` rather than the narrow-menu overlay.

## Council's form keeps its words until the run leaves Preparing

Prepare failure lost the question; budgets did not mark `typed`; late starts closed unrelated sheets.
- `Form::follow` observes the started `Council` and `Form::settle` clears `typed` once `phase` passes
  `Phase::Preparing` without `Phase::Failed`, as prepare runs after `StartCouncil` answers; `budget` and branch
  picks call `Form::touched`; `Form::launch` closes only its sheet via `window::sink_it`.
Rejected: blocking `StartCouncil` until prepare finishes (freezes the sheet); persisting Council forms to disk.
Holds it: `council::live::form::Form::follow`, `Form::settle`, `Form::touched`.
Tests: `person::council::a_question_stays_when_its_council_cannot_start`.
To look at: the form lives in memory only (lost on quit), and a failed tab has no "Start again" button of its own.

## Refusing a worker's ask carries what to do instead

"Tell it what to do" on a worker's ask sent a blank reject and lost the words; expired asks dropped typed words.
- For local workers (`Chat::is_worker`), `ChatView::tell` calls `Chat::refuse` -> `Session::refuse`, passing `why`
  to `answer_because` (`caps.hears_why`, else `steer`) and closing only on `Ok`, as nobody writes directly to a
  worker; `keep_telling` rescues words into the box on expiry; `ChatView::give` puts unaccepted prompts in the box.
Rejected: adding a refusal string to remote `AskAnswer` wire messages (normal chats already send a follow-up).
Holds it: `ChatView::tell`, `ChatView::keep_telling`, `Session::refuse`.
Tests: `person::asks::a_no_to_a_worker_says_what_to_do_instead`.
To look at: tested on Claude (`hears_why`) only; other chats send bare reject + `give` without awaiting, ignore
Send while `send_paused`, and skip `steer_next` on ask drain; words in `Tell it what to do` do not survive quit.

## Settings keeps Repositories in memory and detaches irreversible network writes

Closing Settings dropped Repository forms and aborted `save_relays` in `Adding::add` after spending a one-time code.
- `Host::save_open` keeps `"repositories"` (and its open section); `Adding::add` and `Network::run` detach via
  `spawn_entity` + `crate::tell` (inline or toast); `Adding::check` guards `busy`, Cancel disables while enrolling.
Rejected: keeping every Settings page in `Host::save_open` (keeps Network and Plugins polling alive when closed).
Holds it: `settings::Host::save_open`, `Adding::add`, `Network::run`.
Tests: existing settings and process-environment tests (no test of closing during enrollment).
To look at: unsaved Network, Plugins and Catalog forms still drop on close; `"agents"` stays in `save_open`.

## Small ones

- `drafts::Key::file` uses `os::real` on local paths so removed symlinked worktrees match (`detached_core::drafts`).
- `FileView::save` refuses read-only repos; `draft` stays (`what_is_written_stays_when_its_repository_is_only_read`).
- `Add::add` clones `self.left` instead of taking it so unchecked repos stay unchecked after failure (no test).
- `acceptance::start_draft`/`put_back` keep replaced commit messages; `write_message` skips fresh (`acceptance`).
- `history_edit` calls `forget_conversation` only after `session::delete` succeeds (kernel chat tests).
