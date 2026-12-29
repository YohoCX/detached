# Finish, deletion, worktree recovery, and git safety

2026-12-29

## Finish checks blockers before stopping anything

Finish and `finish_session` missed terminal commands (even strip shells elsewhere), Councils, and background tasks,
stopping work before Archive refused. Decided: `workset::blocker` (`works_in`, `Except::Finish`) checks up front via
`Ptys::at_work_in` and remote `pty::told_in`; Archive also checks strip shells anywhere. Finish and `finish_session`
(`stop_for`) stop mission agents, tasks, processes, and own background tasks; Councils, terminals, git ops, and other
chats refuse. One rule prevents half-stopped missions. Rejected: killing Councils/terminals; a second `plan.rs` check.
Tests: `person finish::a_running_command_is_named_before_a_finish_stops_anything`,
`finish_session_stops_what_goes_on_in_the_mission_unless_a_command_holds_it`,
`calls::worksets::tests::remote_assembly_rechecks_the_preview_and_publishes_in_its_own_workspace`.
To look at: remote hosts poll shells every 2 s, so a fresh command can fail only at Archive; `finish_session` stops
work after approval, so a 30 s stop timeout still leaves work stopped.

## Finish asks only for work that can be lost, and tells the rest

Finish silently dropped ignored files, hid unpushed local `main` commits, and kept drafts without an Open notice.
Decided: `Cleanup::goes` lists ignored paths (files first, up to three) in Delete, Finish, and `finish_session`. Plain
ignored paths are noted without asking; only edited recipe copies (`Cleanup.edited`, e.g. `.env`) ask (or stay in
`finish::clear` if changed later) and trigger `Danger`. `Stock::unpushed` notes unpushed target commits without asking;
kept drafts (mounted, unseen, retried) each post an Open notice (`drafts::say_kept`). Avoids noise on build folders
while guarding unique edits. Rejected: asking on every ignored path or on merged local `main`.
Tests: `person finish::a_finish_names_what_goes_with_the_worktree`,
`person finish::a_finish_says_that_main_is_not_pushed`, `person finish::what_was_typed_opens_again_after_a_finish`.
To look at: ignored files outside `copies` (like a local DB) do not force a sheet; confirm whether unpushed `main`
commits should ask; words typed in a second chat with no conversation are untested.

## Deletion keeps what stays and names what goes

Deleting a mission with a kept worktree dropped queued messages, task trees, and tabs, hid chat files, and called an
upstream-only branch "merged". Decided: `delete_sessions` archives before closing chats so queues stay;
`delete_checkouts` drops task trees only when `!plan.keeps_record()`; `sessions::delete::delete` saves late edits and
closes tabs only for gone missions. `delete_preview` lists up to 100 non-hidden `chat_root` files and marks
upstream-only branches `pushed` ("the server has it"). Rejected: changing `EditSession::Delete` (breaks older hosts).
Tests: `sessions::tests::a_deletion_names_what_its_agents_wrote_and_a_branch_only_the_server_has`,
`person past::what_waits_in_a_mission_outlives_a_deletion_that_leaves_a_worktree`,
`person past::what_was_typed_and_never_sent_outlives_such_a_deletion`.
To look at: single-chat delete/Clear omit `chat_root` files; a failed `preview_delete` probe can close kept tabs.

## One hook closes idle shells before a worktree goes

Agent finish, delete, Finish cleanup, and remote removal left idle shells open (locking folders on Windows, leaking
on Unix); Settings closed local shells even on failure. Decided: `pty::install` wires `Ptys::close_under` to
`AppState::on_leaving`, called by `worktree::remove_with_provider` and `tasks::tree::remove` before git removes the
tree; `finish_session` also closes strip shells via `close_where`; Settings closes local tabs only on `Ok`. One hook
covers every local and remote removal after pre-checks. Rejected: UI `close_in` before removal (missed hosts, agents,
durable shells). Test: `calls::git::tests::a_worktree_tells_what_is_lost_and_stays_while_something_works_in_it`.
To look at: `close_under` matches opening `place.cwd` (not a later `cd`), waits up to 2 s, and skips broker exit.

## Worktree state splits busy, gone, and blocked

Installing worktrees showed as "Install incomplete" under "Needs you"; one banner merged faults under one label; drop
detached live or conflicted repos; failed Pending vanished; Conflict/Unavailable showed a broken retry button.
Decided: `read_worksets` sets `Member.busy` while `session_op_busy` holds, so `session_signal` and `trouble::trees`
show "making the worktree" (`Tone::Runs`) with no buttons. `trouble::trees` includes failed `Provisioning`, splits
`is_gone()` from other faults, and names each state; menu drops use `is_gone()`; `result::Sheet::repair` hides retry
for `Conflict`/`Unavailable`, keeping screens consistent. Rejected: `Provisioning` on copy/install (loses stage).
Tests: `sessions::tests::a_worktree_that_is_being_made_is_told_from_one_that_failed`,
`person missions::a_worktree_that_is_being_made_is_not_told_as_a_fault`,
`person trees::a_mission_goes_on_without_what_is_gone_and_keeps_the_rest`,
`person trees::a_worktree_that_could_not_be_made_says_so_and_offers_only_what_helps`,
`person missions::a_mission_drops_a_repository_that_is_gone`.
To look at: dropping missing repos can empty a mission (only plain case tested); Conflict/Unavailable lack Reveal.

## Gone worktrees can be remade, reclaimed, dropped, or freed

Leftovers blocked remaking a gone worktree; prunable trees blocked its branch; an unplugged disk or deleted branch
trapped Bring back; unlisting a repo broke deletion. Decided: `provision` uses `!present(path)` like `read_worksets`,
`worktree::put_aside` renames leftovers to `<name>.left`, `preview_at` skips prunable unlocked trees, and `free_branch`
unregisters them unless another mission owns them. `resume` reclaims `Stage::Removed` when `checkout()` matches
`generation`; `drop_member` and `result::Sheet::repair` drop gone archived members; `remove_member` trusts `checkout()`
without checking workspace repos. Rejected: deleting leftovers; leaving absent trees `Stage::Ready` (stale claims).
Tests: `person trees::a_worktree_is_made_again_over_what_was_left_in_its_folder`,
`sessions::tests::a_branch_of_a_worktree_that_is_gone_is_free_unless_a_mission_has_it`,
`sessions::tests::a_worktree_that_was_out_of_reach_comes_back_with_its_mission`.
To look at: reclaiming a returned disk needs `member.generation` saved earlier, so unmigrated manifests stay `Removed`.

## Task worktrees save loose work and follow their checkout

Task removal could lose detached commits, fail without git identity, or orphan trees on finish; closing a running task
hid its branch; Rebase raced with workers. Decided: `tasks::tree::remove` commits dirty files with fallback `Detached`
identity, branches unheld detached commits as `<branch>-<sha8>`, deletes branches only when `unheld == 0`, and returns
kept ones. `remove_checked` calls `remove_all` for that checkout; `plan::pass` tells person and lead once via `stays`.
`acceptance::held` blocks only `Action::Rebase` during `plan::at_work` so rebase never re-merges old commits.
Rejected: blocking Merge/Push/Check; sharing `worktree::remove` (tasks auto-commit, skip teardown).
Tests: `sessions::tasks::tests::work_on_a_detached_head_stays_on_a_branch`,
`sessions::tasks::tests::worktrees_of_tasks_go_with_the_worktree_they_worked_for_and_stay_with_it`,
`session::plan::tests::a_task_at_work_holds_a_rebase_and_what_it_leaves_out_is_told`.
To look at: `drop_member` skips task trees; Merge/Push can race `tree::land`; closing asks nothing and lacks put-back.

## Checkout warns on loose commits and names stashes on any error

Leaving a detached HEAD with unique commits lost Git's warning; errors after `stash push` returned a bare `Err`.
Decided: `checkout::left_behind` counts `branches::unheld` commits and prepends a warning with the 10-char SHA; once
`stash_ref` sees a new stash, `smart` maps any error to `StashKept` and warns on failed `drop_stash`. Reusing
`CheckoutResult` keeps wire compatibility. Rejected: a new variant with create-branch UI; checkout as an Activity op.
Tests: `git::checkout::tests::leaving_commits_on_no_branch_is_said`,
`git::checkout::tests::a_stash_is_named_when_git_fails_after_it`.
To look at: checkout is not in `closing::running`, startup skips `detached:` stashes, overwrite checks English stderr.

## Branch deletion checks every ref and leases remote deletes

Local delete warned "only on X" for commits on other branches; remote delete listed nothing and could wipe unseen
pushes. Decided: `branches::delete` checks `--not --exclude=<name> --branches --remotes --tags` and runs `-D` silently
when empty; `delete_remote` checks the tracking ref the same way and sends `--force-with-lease` with its SHA. Cuts
false alarms and guards unseen pushes. Rejected: checking only `HEAD`/upstream; unleased remote deletes.
Tests: `git::branches::tests::delete_lists_commits_not_in_upstream_or_head`,
`git::branches::tests::delete_remote_branch_and_prune`, `person branches::branches_are_made_and_deleted_on_their_page`.
To look at: without a local tracking ref, `delete_remote` sends no lease and skips the unique-commit check.

## Council finders check branch refs and refuse dirty merges

Finder teardown checked `HEAD` instead of `refs/heads/<branch>` and put errors in `Event::Kept.branch`; Take it merged
dirty trees and dropped the row. Decided: `council::tree::finish` checks `ahead()` and compares `refs/heads/<branch>`
to start SHA; `leave()` logs errors and keeps the tree dirty with a valid branch; `tree::merge` finds the tree via
`tree_of` (even detached) and refuses when `ahead()` holds. Rejected: an `Event::Kept` error field; Take it UI change.
Test: `council::tree::tests::finders_keep_branches_with_commits_and_trees_with_changes`.
To look at: UI still shows Take it on dirty rows, hides remote actions (`is_local()`), and logs teardown errors only.

## Missing repository folders offer Locate… in Repositories

Moving or deleting an added folder left a silent empty section while the repository page said "not on the list",
hiding "Locate…". Decided: `repos::list::no_repositories` shows the missing note with "Locate…" and "Remove from the
list" in the empty folder section, keeping discovery free of ghost repos. Rejected: ghost rows in `Workspace::repos`;
migrating settings in `relocate`. Test: `person repos::a_folder_whose_repository_is_gone_says_so`.
To look at: `relocate` skips validation/settings migration, navigates early; direct repo page says "not on the list".

## Small ones

- `tasks::all` keeps lists with `over` (`tasks::tests::a_dropped_task_keeps_its_unfinished_work_on_its_branch`).
- `delete_checkouts` runs `release_all_gone` first (`a_mission_in_history_goes_though_its_worktree_went_by_hand`).
- `finish_session` reports `half_done` state (`a_finish_that_stops_halfway_says_what_is_done_and_goes_on_from_there`).
- `AppState::stop_scripts` stops worktree scripts on quit (`a_worktree_in_the_making_stops_with_the_app`).
- `app/src/main.rs` wires the Unix terminal broker via `pty::install` so shell updates and the leaving hook fire.
To look at: `AppState::stop_scripts` runs only on normal quit; a crash or hard kill is not covered.
