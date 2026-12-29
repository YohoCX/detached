# Receipts, completed writes, and fresh checks before acting

2026-12-29. Rules from mends on receipts, follow-up failures, stale checks, and safe retries.

To look at: Checked on macOS; Linux and Windows runs are still open for core (forge, git::pull, sessions), kernel,
and the UI tests named below.

## A completed write stands though a follow-up step fails

Creating an MR, dispatching a GitHub workflow, merging with branch deletion, finishing a mission, or saving tasks
looked failed after the real change landed, inviting duplicate tries and skipping hooks, refreshes, or closes.
Once the main write lands, follow-up reads, cleanup, or derived files never fail the call: `Forge::create` uses
`forge::made` from the POST reply and input; `Forge::run` returns `Ok(None)` when the run is not visible yet;
GitHub merge branch-delete, `finish::noted` history writes, and `tasks::change` notes log with `logger::warn`.
Why: calling a done write failed invites duplicate side effects; pages, lists, and later edits reload the rest.
Rejected: warning wrappers on every write (`Option<Pipeline>` only where no id exists); synthetic fake run ids.
Code: `forge::made`, `GitHub`/`GitLab::create`, `GitHub::run`, `GitHub::act`, `finish::noted`, `tasks::change`.
Tests: core `what_the_server_did_stands_though_the_next_step_fails`,
`a_change_is_told_as_saved_though_the_notes_of_it_are_not`;
kernel `a_mission_that_is_gone_is_told_as_finished_though_its_record_was_not_written`.
To look at: GitHub branch-delete errors (even 403) only log with no UI notice; `GitHub::run` still runs `latest()?`
before POST and polls 10 s on a tag; a failed `Edit::Record` in `finish::noted` leaves its pending history entry.

## Receipts make retries idempotent on Start and Tasks

Pressing Start again after a lost remote answer created duplicate missions, and an empty or bad prompt left an orphan.
`Start` carries a receipt kept in `today.sent` with the last-sent payload until it begins or the box is cleared.
`calls::chat::open::begin` checks `whole` first, serializes starts under `OneStart`, keeps 32 receipts in
`missions.begun`, and reopens a live mission (even after its chat closed); an archived one begins anew. Tasks keep
`List::receipts` (read by 0.11.3, remembers removed tasks) and `Task::receipt` (finds ids for relative `after` links).
Why: lost answers happen on remote links; a 32-entry cap survives restarts without unbounded growth.
Rejected: dropping `List::receipts` (breaks 0.11.3 and forgets deleted tasks); letting overlapping starts race.
Code: `calls::chat::open::begin`, `today::start::Field::start`, `sessions::tasks::edit::apply`.
Tests: person `work_whose_answer_was_lost_begins_once`; core `a_call_made_again_links_to_the_task_it_made_before`;
kernel `work_that_is_sent_again_leads_to_the_mission_it_began`, `work_that_cannot_begin_leaves_no_mission`.
To look at: a 0.11.3 host ignores `Start::receipt`, so a repeat makes a second mission; `open::begin` still sets
`model`/`effort` and checks `takes_no_images` after `mission()` creates the folder, without removing it on error.

## Open MRs are refused early and reused only on matching words

A person could write a full MR only to lose it to an open MR, or open one missing unpushed commits.
`acceptance::publish` treats an open MR on the same target as success only when bare title and body match (a
lost-answer retry); else it errors so the form keeps the words. `forge::new_mr` sets `NewMr::open` so the form stops
before typing; `forge::create_from` calls `check_pushed` and `Form::way` refuses when `status.ahead > 0`.
Why: one rule covers form and agents, keeps lost-answer publish idempotent, and needs no new `Outcome` variant.
Rejected: adding `Outcome::AlreadyOpen` on the wire; overwriting an open MR's title and description.
Code: `sessions::acceptance::publish::publish`, `forge::new_mr`, `forge::create_from`, `forge::request::Form::way`.
Tests: core `a_request_that_is_open_already_is_not_told_as_the_one_that_was_written`,
`no_request_is_made_without_the_commits_that_are_only_here`;
person `words_for_a_request_that_is_open_already_stay`, `a_branch_that_can_have_no_request_says_why`.
To look at: if a forge edits title or body, a real retry mismatches; the form shows text without inline Push or MR
links; `new_mr` ignores a failed `find_mr`; standalone `create_mr_from` leaves same-branch checks to the forge.

## Remote acceptance counts ended runs

Retrying a failed remote MR creation that hit the same error hung for the 10 s `LATE` timeout every time.
`acceptance::Run` adds `#[serde(default)] ended: u64`, bumped in `acceptance::start` on every completion, and
`requests::open_requests` compares `(run.ended, opened(run, &rows))` with `before`.
Why: wakes observers on identical repeat errors while staying compatible with 0.11.3 hosts.
Rejected: returning outcomes in the `AcceptSession` reply (breaks wire compatibility with 0.11.3).
Code: `workset::acceptance::start`, `workset::requests::open_requests`.
Tests: kernel `host_review_keeps_partial_results_and_refuses_a_concurrent_batch`.
To look at: against a 0.11.3 host (`ended` stays 0), an identical repeat error still waits out the 10 s `LATE` timer.

## Home waits on the plan only for a chosen branch or base

Pressing Start right after choosing a branch or base skipped validation and trapped the mission in Preparing.
`Field::planned` holds Start (via `asked` / `go_on`) until `plan_beginning` replies only when a custom branch or base
is set; usual starts go at once without waiting on a slow machine.
Why: keeps usual starts fast on remote hosts while catching refused custom branches on Home.
Rejected: blocking every usual Start on `plan_beginning`; adding branch editing inside Preparing.
Code: `today::branch::Field::planned`, `today::start::Field::ready`.
Tests: person `work_does_not_begin_on_a_branch_git_refuses`, `usual_work_starts_at_once_on_a_slow_machine`.
To look at: if `plan_beginning` errors, `planned` lets Start run; failed Preparing still offers only Try again.

## Forced finish drops only worktrees the card showed as unclean

Allowing an agent's forced finish after a delay discarded files written in a worktree the card showed as clean.
`sessions::finish_session` takes `lose: &[String]` from `FinishPreview::unclean()` instead of `force: bool`, and
`check_finish` refuses any dirty worktree not in `lose`.
Why: approval covers only the worktrees shown as dirty, without a second approval step.
Rejected: a single `force: bool` over all worktrees; hashing full file status digests into approvals.
Code: `FinishPreview::unclean`, `sessions::finish_session`, `provision::lifecycle::check_finish`.
Tests: person `what_is_written_after_the_card_outlives_a_forced_finish`.
To look at: edits before Allow in an already-dirty worktree are still lost; Settings worktree removal is not in code.

## Pull checks the branch under the checkout lock

Switching branches during a slow fetch let `pull` fast-forward the newly checked-out branch instead of aborting.
`git::pull::pull` snapshots `current` before fetch and refuses under `locked` if the branch moved. It checks `cancel`
before `merge --ff-only`, but does not pass `cancel` into the merge itself.
Why: stopping a merge midway risks half-written files; checking under `locked` avoids holding it across network fetch.
Rejected: passing `cancel` into `merge --ff-only`; locking the checkout during fetch.
Code: `core::git::pull::pull`.
Tests: core `a_pull_leaves_the_branch_one_switched_to_alone`.
To look at: only branch name is re-checked, not `HEAD` SHA; cancel cannot stop a merge hook/LFS or `sync_lock` wait.

## Startup checks the manifest on disk before resuming a mission

A mission archived after failed preparation woke on restart, recreated worktrees, and ran its agent.
`kept::init` checks each `Begun` manifest on disk (`archived.is_none()`); `begin_worktrees` calls `provision::active`.
Why: `chat::init` runs before `workspace::init` and inactive workspaces never load, so disk state is authoritative.
Rejected: relying on `Workspace::sessions_in` at startup or reordering init alone.
Code: `kernel::chat::kept::init`, `sessions::beginning::begin_worktrees`.
Tests: person `a_mission_archived_before_it_could_be_prepared_never_begins`.
To look at: `sessions::provision` lacks `active(&set)?`; `forget_kept` leaves `begun` in `ui.json` until restart.

## A kept Council form re-checks on open, and Start waits for it

Reopening a kept Council form trusted an old head, Start stayed enabled while checking, and `0.5` parsed as 0.
`open_form` calls `check` on a kept non-busy form, `Form::starts` waits while `!checked`, and `budget` needs `>= 1.0`.
Why: preserves typed words across close and reopen without launching against a stale preview.
Rejected: dropping forms on close; watching every repo head while a form is closed.
Code: `council::live::form::open_form`, `Form::starts`, `council::live::form::budget`.
Tests: person `a_form_left_and_opened_again_is_checked_again`.
To look at: `Form::branch_comes` stops watching after the first branch loads, so a move while open is not re-checked;
trust buttons (`Accept`, `Mark`) stay clickable while `busy`.

## Small ones

- Go on in a new mission falls back on refused titles and names `Item::Attached` (`open::mission`, `Earlier::read`).
- Continue in terminal reads `transcript` before opening the terminal (`chat::session::continue_in_terminal`).
- Fix card Retry re-runs `Preview`, shows re-check running, hides Re-check after merge, hides old errors (`FixCard`).
- Finish sheet rebuilds `Stock` when missions change while open (`app::sessions::finish::Sheet::follow`).
- Commit message sheet checks live `staged`, hides stale Copy, keys Copy per repo (`mission::message`).
- HTTP plugin runs right after typing check `missing_for` on the fresh read (`PluginFile::run_line`, `Run::outcome`).
- New branch starts at the sheet's opening head commit via `BranchState::from` across all three entry points.
To look at: Fix card lacks tests for second re-check and hiding Re-check on a taken Fix, and two links still use
`Workspace::global`; Finish `follow` skips re-reading `trees` and `unseen` drafts; new branch uses the window's
last-seen head (or `HEAD` if unread); continue in terminal refuses a fresh session whose transcript is not on disk.
