# One judge of status across pipelines, councils, merge requests and agents

2026-12-29

## Match pipeline status whole, without wildcards

A cancelled, manual or skipped pipeline was told as "Checks passed, ready to merge" and listed under "Ready to ship"
because unknown statuses fell through wildcard arms and ranked below `Success`.

- `kernel::forge::urgency` ranks every `PipelineStatus` explicitly: `Failed`, `Running`, `Pending`, `Cancelled`,
  `Manual`, `Success`, `Skipped`. Every consumer (`checks_of`, `RepoFacts::pipeline`, `forge::runs`, `forge::merge`)
  matches without a wildcard.
- `Cancelled` and `Manual` become `Checks::Stopped` and `Pipe::Stopped`: the mission says "Checks were cancelled" or
  "Checks start by hand" and stays out of "Ready to ship", while the MR page keeps `Merge…` enabled where the forge
  allows it. `Skipped` counts as no checks (`Checks::None`, `Pipe::Calm`), so a repo with only skipped runs can still
  be ready without claiming checks passed.
- Rule: `kernel::forge::urgency`, `checks_of` (`app/src/sessions/mission/facts.rs`), `next` (`mission/next.rs`),
  `MergeWidget::{button,status}` (`app/src/forge/merge.rs`).
- Tests: `urgency_ranks_cancelled_and_manual_above_success_and_skipped_below`,
  `cancelled_manual_and_skipped_checks_are_not_passed`, `stopped_and_skipped_pipelines_are_not_told_as_passed`.

Rejected: a new shared status struct carrying tone and text across crates, because `Tone` lives in `kit`, which `core`
and `kernel` do not depend on; blocking `Merge…` on cancelled or manual pipelines, because the forge may allow it.

To look at: `MergeWidget::status` still says "Ready to merge" when a pipeline is running or pending and the forge
reports no blocking hold; check whether that should also warn.

## Dismissed council findings stay dismissed unless severity rises

A gate said "Do not ship" and told an agent to fix a finding the owner had already dismissed, while the Council list
marked the task bad for the same finding.

- `Prior` records `dismissed: Option<Severity>` (`serde(default)` for old records), filled by `track::priors`.
  `State::dismissed_before` checks whether a finding linked via `same_as` matches a dismissed prior at the same or
  lower severity; a higher severity reopens it, matching `track::fate`.
- `State::gate` skips `dismissed_before` findings, `findings_summary` separates them under `dismissed before` with an
  inline note, and `finding::stands` ignores dismissed and deferred findings when counting open majors.
- Rule: `State::dismissed_before` (`core/src/council/record/apply.rs`), `State::gate` (`record.rs`),
  `finding::stands` (`app/src/council/finding.rs`).
- Tests: `a_dismissed_finding_does_not_block_a_gate_unless_its_severity_rose`,
  `a_gate_ignores_a_dismissed_finding_unless_its_severity_rose`,
  `a_dismissed_finding_does_not_block_a_gate_or_mark_the_list_bad`.

Rejected: passing a side map of dismissed keys into `State::gate`, because keeping `dismissed` on `Prior` in the record
lets replayed records decide the same rule on their own.

To look at: if a verifier fails to link a repeat finding with `same_as`, it still looks new and will block a gate.

## Standing findings follow their latest settled round, and non-review modes tell their answer

Open findings vanished from Home and Mission as soon as a later round cancelled, failed, ran or omitted them. Neutral
code facts from triage or dialectic waited at Home as findings to mend, and finished brainstorm, dialectic and triage
rounds said "nothing found" and "No critical or major findings".

- `Thread::standing` walks a thread's marks newest-first while its fate is `Open` or `FixReady`. `owner_findings`,
  `ready_fixes` and `Councils::findings` pick the newest settled round from it instead of checking only the last round
  and last mark, keeping `council_seen_key` tied to the finding's own round.
- `State::seeks_findings` excludes `triage`, `dialectic` and `brainstorm` (and any round with an outcome, synthesis or
  ideas) from `track::standing`, so neutral facts never become findings to mend.
- `finding::answer`, `found`, `result`, `told` and `stands` report what non-review modes give ("3 ideas",
  "Recommended: …", and "Done" instead of "No critical or major findings") across the round head, Council list, task
  page and Mission panel.
- Rule: `Thread::standing` (`core/src/council/track.rs`), `State::seeks_findings` (`core/src/council/record/apply.rs`),
  `finding::{answer,found,stands}` (`app/src/council/finding.rs`).
- Tests: `owner_findings_keep_prior_open_rounds_and_skip_triage_and_debate_facts`,
  `open_findings_stay_after_a_cancelled_round_while_debate_facts_do_not_wait`,
  `non_review_councils_show_their_answer_instead_of_nothing_found`.

Rejected: hiding settled findings while a newer round runs, because an active or cancelled re-check has not fixed them;
keying Home's seen state by the last round, which would resurface already-seen findings after a new round.

To look at: a custom non-review mode under another name is only recognized once it emits an outcome, synthesis or idea;
while still running it reads as a review.

## Agent readiness checks CLI and adapter together and refreshes stale login state

When a required adapter was missing, the chat offered only "Restart" and named a nonexistent "Agents page", and did not
reopen after the adapter was installed. Login state went stale after an auth-failed turn, after logging in from a
terminal, or when reopening the cached Settings page.

- `Agents::hindrance` checks both the CLI and any required adapter in one place; `Agents::missing`,
  `Chat::agent_hindrance`, `Chat::agent_missing`, the chat banner and the agent picker all read from it. When the
  adapter is missing, the chat offers "Install" leading to Installed agents in Settings and reopens once installed.
- `Agents::note_turn` triggers a scan after an auth-failed turn or a turn that succeeds while marked logged out;
  `ChatView` scans on window activation while logged out; `settings::agents::reset_scan` resets `loaded` when the
  Settings screen closes or switches to Installed agents so every visit rescans without dropping unsaved path drafts.
- Rule: `Agents::hindrance` and `Agents::note_turn` (`kernel/src/agents.rs`), `Chat::agent_hindrance`
  (`kernel/src/chat/renew.rs`), `settings::agents::reset_scan` (`app/src/settings/agents.rs`).
- Tests: `missing_adapter_names_installed_agents_page`,
  `missing_is_true_when_the_required_adapter_is_not_installed`,
  `a_chat_whose_adapter_is_missing_offers_install_instead_of_restart`,
  `login_state_refreshes_after_a_login_error_window_focus_and_settings`.

Rejected: adding a new `Cause` variant to backend turn failures, so older hosts stay wire-compatible; dropping the
cached Installed agents view on close, which would lose unsaved CLI path edits.

To look at: auth failures are matched from error text in `Agents::note_turn`, so an unfamiliar provider message could
miss a rescan until the next focus or periodic scan.

## Machine reach, hand-run checks, and unpushed branches

Offline hosts kept "Connected now" on devices, paused hosts offered new pairing, incompatible hosts offered retry,
hand-started `check` runs saved no verdict, and never-pushed branches folded into "up to date".

- `reach` (`app/src/remote/machines.rs`) matches `LinkState` whole (`Off` -> retry, `Revoked`/`Unknown` -> pair,
  `Incompatible` -> Updates, `Gone` -> none); `Remote::set_state` clears `devices.online` off `Online`.
- `processes::start_check` (`core/src/processes/check.rs`) streams `check` on a PTY while writing `latest.json`
  under the gate lock; `kernel::proc` routes `check` there and calls `invalidate::checked` on unstopped exit.
- `RepoStatus::unpushed` (`serde(default)`) marks untracked branches with commits not on `--remotes` when a remote
  exists; `remote_stand` (`app/src/repos/status.rs`) drives `stands` and `checkouts::step`.
- Rejected: duplicating `gate::run_check`'s blocking loop in `proc`, or nagging repos without any remote.
- Tests: `starting_check_records_gate_verdict_and_stopping_keeps_previous_one`,
  `every_link_state_maps_to_its_own_reach_and_offline_host_never_says_connected_now`,
  `unpushed_marks_untracked_branch_with_remote_commits_only`.

To look at: `has_remote` skips `includeIf` remotes; `shell/remote_state.rs` still offers retry on version mismatch.

## Small ones

- GitLab `locked` merge requests now map to `MrState::Open` with a `"being merged"` hold instead of `MrState::Closed`,
  and `state.forge.done` caches only `MrState::Merged` (dropping its key after `mr_action_on`) so closed or locked MRs
  are never stuck stale (`core/src/forge/gitlab.rs`, `core/src/forge/mod.rs`;
  `gitlab_locked_and_closed_mrs_stay_fresh_and_wip_drafts_mark_ready`).
- Legacy `WIP:` and `[WIP]` draft prefixes are stripped by one helper `core::forge::strip_draft`, shared by GitLab's
  `SetDraft` and `app::forge::mr::bare_title` (`strips_legacy_wip_prefixes_of_drafts_only`).
- `Agents::start`'s periodic scan also runs while any provider is `LoginStatus::LoggedOut`, not only while a session
  can be renewed (`kernel/src/agents.rs`).
- Missing CLI and adapter errors in `crates/acp/src/lib.rs` now name "Installed agents in Settings" instead of
  "the Agents page".
- Checks tab and Mission tab badges include local repository checks (`Failed`, `Broken`, `NotAccepted`) via
  `checks::own_badges` (`app/src/sessions/checks.rs`; `allowed_to_fail_job_warns_and_own_check_failure_badges_tabs`).
- `allow_failure` failed CI jobs move to a warning bucket in `checks::bucket` instead of counting as failures.
- Multi-branch missions headline "Waits before merge" when held (`card::headline_for`;
  `held_multi_branch_mission_never_headlines_ready_to_merge`).
- `machines::work_on` counts repos and missions across all workspaces on the machine, `shut_out` finishes via
  `kernel::spawn` and `crate::tell`, and `Command::List` no longer wipes `fault` on `Ok`.

To look at: the GitLab merge call still uses the shared 10 s HTTP timeout; a slow merge can still error on the write
even though the MR is no longer stuck as `Closed` afterwards.
