# One judge of status across pipelines, councils, missions and agents

2026-12-29

## Match pipeline status whole, without wildcards

Cancelled, manual and skipped pipelines read as "Checks passed, ready to merge" and appeared in "Ready to ship"
because wildcard arms ranked below `Success`.

- `kernel::forge::urgency` ranks every `PipelineStatus` explicitly (`Failed`, `Running`, `Pending`, `Cancelled`,
  `Manual`, `Success`, `Skipped`). Consumers (`checks_of`, `RepoFacts::pipeline`, `forge::runs`, `forge::merge`)
  match without wildcards.
- `Cancelled`/`Manual` map to `Checks::Stopped` and `Pipe::Stopped` (out of "Ready to ship", while `Merge…` stays
  enabled where the forge allows it). `Skipped` counts as no checks (`Checks::None`, `Pipe::Calm`).
- Rule: `kernel::forge::urgency`, `checks_of` (`mission/facts.rs`), `next` (`mission/next.rs`),
  `MergeWidget::{button,status}` (`forge/merge.rs`). Tests:
  `urgency_ranks_cancelled_and_manual_above_success_and_skipped_below`,
  `cancelled_manual_and_skipped_checks_are_not_passed`, `stopped_and_skipped_pipelines_are_not_told_as_passed`.
- Rejected: a cross-crate status struct with `Tone` (`core`/`kernel` lack `kit`); blocking `Merge…` on stopped runs.
To look at: `MergeWidget::status` still says "Ready to merge" when a pipeline runs and the forge reports no hold.

## Dismissed council findings stay dismissed unless severity rises

A gate said "Do not ship" on a finding already dismissed, while the Council list marked the task bad for it.

- `Prior` stores `dismissed: Option<Severity>` (`serde(default)`), filled by `track::priors`. `State::dismissed_before`
  skips `same_as` matches at the same or lower severity and reopens higher severity, matching `track::fate`.
- `State::gate`, `findings_summary` and `finding::stands` ignore dismissed and deferred findings.
- Rule: `State::dismissed_before` (`council/record/apply.rs`), `State::gate`, `finding::stands`. Tests:
  `a_dismissed_finding_does_not_block_a_gate_unless_its_severity_rose`,
  `a_gate_ignores_a_dismissed_finding_unless_its_severity_rose`,
  `a_dismissed_finding_does_not_block_a_gate_or_mark_the_list_bad`.
- Rejected: a side map of dismissed keys into `State::gate`, which would break standalone record replay.
To look at: a repeat finding that a verifier fails to link via `same_as` still looks new and blocks a gate.

## Standing findings follow their latest settled round, and non-review modes tell their answer

Open findings vanished when a later round cancelled or omitted them, neutral facts from triage or debate waited on
Home, and non-review modes said "nothing found".

- `Thread::standing` walks marks newest-first while fate is `Open` or `FixReady`; `owner_findings`, `ready_fixes` and
  `Councils::findings` keep `council_seen_key` tied to the finding's own settled round.
- `State::seeks_findings` excludes `triage`, `dialectic` and `brainstorm` (and rounds with outcomes, syntheses or
  ideas); `finding::{answer,found,result,told,stands}` report their real answers.
- Rule: `Thread::standing` (`council/track.rs`), `State::seeks_findings`, `finding::{answer,found,stands}`. Tests:
  `owner_findings_keep_prior_open_rounds_and_skip_triage_and_debate_facts`,
  `open_findings_stay_after_a_cancelled_round_while_debate_facts_do_not_wait`,
  `non_review_councils_show_their_answer_instead_of_nothing_found`.
- Rejected: hiding findings during a newer round, or keying seen state by the last round.
To look at: a custom non-review mode is recognized only once it emits an outcome, synthesis or idea.

## One agent readiness and CLI version check everywhere

Pickers offered unchecked remote agents and broken CLIs, Settings and direct Codex skipped the signed catalog, old CLIs
warned in Claude chats while hard-failing Codex and ACP, and missing adapters or stale logins gave wrong hints.

- `Agents::hindrance` (`kernel/src/agents/readiness.rs`) is the one judge of `Off`, install state, `Checking` (local
  and remote while `!loaded`), `NoCli`, `NoAdapter`, `BrokenCli`, `OldCli`, `BlockedCli` and `LoggedOut`. `Who`, First
  start, `today/start` (via `Agents::available`), the chat banner, Settings and `host/agents` all read it.
- `adapters::check_cli_for` and `adapters::check_launch` (`core/src/adapters/cli.rs`) always consult the signed catalog
  (plus any adapter entry) across `Row::verdict`, Claude, Codex and ACP: chats warn on `Old` and `Blocked`, while
  isolated kinds refuse both.
- `Agents::note_turn`, window activation on logged-out chats and `settings::agents::reset_scan` refresh stale logins.
- Tests: `check_cli_for_and_check_launch_enforce_one_rule_across_providers`,
  `a_codex_below_the_floor_or_blocked_warns_a_chat_and_refuses_a_participant`,
  `acp_below_the_floor_or_blocked_warns_a_chat_and_refuses_a_participant`,
  `hindrance_and_verdict_cover_every_readiness_state_including_catalog_blocked_codex`,
  `remote_unloaded_agents_are_marked_checking`, `missing_is_true_when_the_required_adapter_is_not_installed`,
  `a_chat_whose_adapter_is_missing_offers_install_instead_of_restart`,
  `login_state_refreshes_after_a_login_error_window_focus_and_settings`.
- Rejected: hard-failing `Kind::Chat` on `Cli::Old`/`Blocked`, which breaks the existing Claude chat warning contract;
  excluding logged-out agents when no logged-in agent exists, which blocks starting a chat to log in from Home.
To look at: decide whether `Cli::Blocked` in `Kind::Chat` should stay a warning across all three drivers or hard-stop;
auth rescans still match provider error text in `Agents::note_turn`.

## One mission state across menu, Home, and switcher, with three-state acceptance previews

Missions with failed checks or landed commits turned green as Ready whenever their preview was unheld or re-running.
Checkout troubles made only the menu count Needs you, `MAIN` tasks/Councils were missing from the menu, loose chats
ignored wakes/workers/Councils, and `places` double-counted foregrounded workers and skipped running pipelines.

- `sessions/state.rs` caches `Preview::{Unknown, Ready, NotReady}` by `(scope, mission)` and checkout/main heads
  (`keep_preview`, `preview`). `Facts::follow` updates it; `finished` requires `Preview::Ready`, keeping the last
  verdict during a run and treating unknown as `Quiet`.
- `shell/data.rs` derives menu `State` solely from `MissionState` (checkout troubles stay in the subtitle). `shell`
  shows non-chat `MAIN` work (`main_extra_state`) as "All repositories" and grades loose chats via `chat_state`.
  `kernel/src/places.rs` deduplicates foregrounded chat sessions against `inbox::workers` and counts running MR runs.
- Tests: `verdict_of_distinguishes_ready_from_failed_and_already_landed`,
  `unheld_preview_requires_known_ready_and_keeps_last_verdict_while_running`,
  `a_mission_with_a_failed_check_stays_not_ready_while_rechecking_or_away`,
  `checkout_trouble_does_not_mark_mission_waiting`, `running_pipeline_counts_as_working_in_places`,
  `waiting_task_on_all_repositories_appears_in_menu_and_matches_home`.
- Rejected: making checkout troubles count as `Needs you` everywhere, which disagrees with Home and Dock alerts and
  would hide an actively running agent under a checkout fault.
To look at: a mission never opened on Home or Mission panel stays `Quiet` until its acceptance preview is loaded once.

## Machine reach, hand-run checks, and unpushed branches

Offline hosts kept "Connected now", paused or incompatible hosts offered wrong actions, hand-started `check` runs
recorded no verdict, and never-pushed branches folded into "up to date".

- `reach` (`remote/machines.rs`) matches `LinkState` whole; `Remote::set_state` clears `devices.online` off `Online`.
- `processes::start_check` (`core/src/processes/check.rs`) writes `latest.json` under the gate lock; `kernel::proc`
  calls `invalidate::checked` on unstopped exit.
- `RepoStatus::unpushed` (`serde(default)`) marks untracked branches with unpushed commits when a remote exists.
- Tests: `starting_check_records_gate_verdict_and_stopping_keeps_previous_one`,
  `every_link_state_maps_to_its_own_reach_and_offline_host_never_says_connected_now`,
  `unpushed_marks_untracked_branch_with_remote_commits_only`.
To look at: `has_remote` skips `includeIf` remotes; `shell/remote_state.rs` still offers retry on version mismatch.

## Small ones

- Home reads `Session::failure_reason` (`session/turns.rs`, `today/asks.rs`) so `OutOfExtraUsage` shows its own reason
  instead of an earlier error (`out_of_extra_usage_shows_its_reason_on_home_instead_of_an_earlier_error`).
- Agents tab badge and Mission panel share `team::at_work` (workers + fixers, no Councils), and `Councils::group`
  separates `Life::Paused` from `Life::Running` (`at_work_counts_workers_and_fixers_and_excludes_councils`,
  `paused_councils_are_summarized_as_paused_and_not_running`).
- First start checks `Workspace::loaded_in` before counting folders (`Repos::Scanning` vs `Found(0)`), and Home
  distinguishes "All repositories are read only" from "Add a repository"
  (`empty_folder_unusable_agent_and_read_only_repos_tell_the_truth`).
- GitLab `locked` MRs map to `MrState::Open` with `"being merged"`, `state.forge.done` caches only `MrState::Merged`,
  and `core::forge::strip_draft` strips `WIP:`/`[WIP]`
  (`gitlab_locked_and_closed_mrs_stay_fresh_and_wip_drafts_mark_ready`, `strips_legacy_wip_prefixes_of_drafts_only`).
- `Agents::start` rescans while any provider is `LoggedOut`; ACP missing errors name "Installed agents in Settings".
- Checks/Mission badges include local checks (`checks::own_badges`); `allow_failure` jobs warn; held multi-branch
  missions headline "Waits before merge" (`allowed_to_fail_job_warns_and_own_check_failure_badges_tabs`,
  `held_multi_branch_mission_never_headlines_ready_to_merge`).
- `machines::work_on` counts across workspaces; `shut_out` uses `kernel::spawn`/`tell`; `Command::List` keeps `fault`.
- `core::forge::last_runs` (re-exported by `kernel::forge`) deduplicates GitHub PR workflow runs before rollup
  (`github_pr_rolls_up_only_the_newest_run_of_each_workflow`).
- `finding::stands` and `FixCard` show paused rounds as `Paused` / `re-check paused` with `Go on` on the Fix card
  (`a_paused_council_and_fix_recheck_say_paused_and_offer_go_on`).
- `flow::note` says "Nothing found" unless findings lack raw records; `participant_dot` pairs tone and label
  (`flow_says_nothing_found_unless_findings_lack_raw_records`, `participant_dot_pairs_tone_and_label`).
- Adapter download errors stay off `Agents::hindrance`, render under the row in Settings, and clear on a good
  check or a scan once no adapter is missing (`a_failed_download_does_not_block_a_working_agent_and_clears_on_check`,
  `a_failed_adapter_download_keeps_version_and_login_and_clears_on_check_again`).
To look at: the GitLab merge call still uses the 10 s HTTP timeout, so a slow merge can still error on the write.
To look at: GitHub PR detail rolls up Actions runs only, not commit statuses; TaskView::looping still says running.
