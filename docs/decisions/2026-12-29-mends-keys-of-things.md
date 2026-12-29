# Keys of repositories, scopes and chats

2026-12-29. Rules settled across repository keys, env files, UI scopes, agent handovers and chat controls.

## Repository choices carry into worktrees
Accounts, MR remotes, skill switches and trust set on a repo were ignored in its worktrees and missions; removing a
repo kept its worktrees listed, and bare-repo worktrees got tangled with their parent folder.
- Look up `repo_accounts`, `forge_accounts` and `mr_remotes` on the checkout first, then the main checkout; saves
  replace alternate path spellings, and `relocate_repo` copies them along.
- Key repo skills by the main checkout path while honoring legacy worktree keys there; pass trust from `access()`
  into `Skills::load_trusted` rather than re-checking the worktree path.
- Share `discovery::worktree_of` with `knowledge::repo_main`, skip worktrees of excluded repos, resolve `.git` files
  in `add_linked`, and match external-main worktrees in `edit_worktree`.
- Rejected: collapsing worktree writes onto the main key (a worktree may keep its own choice).
- Rule: `settings::kept`, `settings::kept_for`, `skills::of_repo`, `discovery::worktree_of`.
- Tests: `what_is_chosen_for_a_repository_holds_in_its_worktrees`, `a_mission_goes_by_the_account_of_its_repository`,
  `a_skill_turned_off_or_trusted_for_a_repository_is_so_in_its_worktrees`,
  `worktrees_leave_the_list_with_their_repository`, `worktrees_of_a_repository_whose_git_is_a_file_are_listed`,
  `the_folder_of_a_bare_repository_is_no_checkout_of_its_worktrees`.

To look at: `--separate-git-dir` worktrees lack a main path in `.git`, so repo choices do not reach them.
`repo_accounts` is still one account per repo (not per HTTPS host), and `SettingsTab::accounts` reads it without
`kept_for`. Path-sensitive tests (`settings`, `skills`, `git::discovery`, `plugins::host`) still need Linux/Windows.

## Secrets leave committed env files and stay in their repo
Marking a variable secret left its plain value in `http-client.env.json` and saved it globally across repos.
- `Keep::Secret` writes to `Place::repository` for the active workspace (global only outside any workspace), then
  strips the variable from committed env files along the folder chain.
- The fill box states this before saving; values in `$shared` or unwritable files stay and are reported after.
- Rejected: editing `$shared` (other environments read it) or only warning (the store shadows and hides the leak).
- Rule: `core::plugins::host::keep::keep` (`take_from_files`).
- Tests: `a_value_kept_as_a_secret_leaves_the_files_that_are_committed`,
  `a_secret_of_a_request_file_is_of_its_repository_in_this_workspace`,
  `a_value_made_a_secret_leaves_the_file_and_is_told`.

To look at: `secrets::check_var_name` still allows only ASCII letters, digits and `_`, rejecting names like `api-key`.

## Private request files run in the checkout that opened them
Private files lie in `.git/detached/`, so `api::repo_root` missed them and worktrees read the main repo's env files.
- `git::checkout_of` finds the checkout even inside `.git`; `plugin::opens_from` records the opening checkout, and
  `env::used_in` uses it when it shares the same common git dir.
- Environment picks fall back to the legacy per-file key; `NewPrivate` captures its scope, disables Cancel while busy,
  and surfaces errors if closed mid-create.
- Rejected: keeping private files per worktree, which would split them across every mission.
- Rule: `core::git::checkout_of`, `core::plugins::host::env::used_in`, `app::files::plugin::PluginFile::env_keys`.
- Tests: `a_private_file_is_used_in_the_checkout_it_was_opened_from`,
  `private_files_stand_beside_those_of_a_repository`,
  `a_private_file_keeps_the_environment_picked_in_an_earlier_version`.

To look at: `plugin.from` is keyed by `(scope, path)`, so opening the same private file from two worktrees at once
switches both tabs to the last checkout that opened it.

## UI keys isolate each workspace and machine
Board picks, diff review notes and mission drafts collided across workspaces or machines, and remote deletes leaked
client drafts and copied attachments.
- Build scoped keys with `ScopeId::ui_key` and match prefixes with `ScopeId::ui_prefix` (local dot-joined and remote
  JSON-array keys); call `forget_mission` on the client after remote mission deletion.
- Read legacy unscoped keys as a fallback; for remote diff notes, only when no local workspace shares that id.
- Rejected: mutating or deleting legacy keys, so older builds still read them and local notes are never clobbered.
- Rule: `ScopeId::ui_prefix`, `kept::forget_mission`, `diff_notes::Review::new`, `board::format::board_state_keys`.
- Tests: `the_board_of_earlier_versions_shows_until_a_workspace_picks_its_own`,
  `notes_on_another_machine_are_apart_and_the_old_ones_are_found`,
  `what_is_kept_of_a_mission_goes_with_it_on_any_machine`.

To look at: `forget_conversation` still uses substring `contains(id)`, saved tabs of deleted missions in
`dock/saved.rs` are not pruned, and file-viewer picks (`plugin.file.*`) remain unscoped.

## A conversation stays with its own agent across handovers
After a failed handover start, the next message opened the old agent's conversation under the new agent, refiled it
under the wrong agent and blocked switching back; wakes and slash commands also handed over early, and tasks stayed
on the old agent or model.
- `Chat::goes_on` resumes a session only for its own provider, and `index::agent` trusts `owner` over `home.provider`.
- A failed start may hand back to the earlier agent, resuming its untouched conversation via `left()`.
- Only a person's non-slash prompt triggers a staged handover (`Session::hands_over`), separate from `start_fresh`.
- Handing a lead over writes its full `Lead` to `tasks.json` (`plan::lead_moved`); workers resume only on the same
  provider (`Run::worker_is_of`), and live model/effort edits update `tasks.json` (`plan::lead_works_on`).
- Rejected: holding `Chat.provider` until `Opened` (handover after failed open recovers cleanly) and reading the live
  lead in `worker::spec` (writing `tasks.json` keeps closed leads current).
- Rule: `Chat::goes_on`, `index::agent`, `Session::hands_over`, `plan::lead_moved`, `Run::worker_is_of`.
- Tests: `a_talk_stays_with_its_agent_when_another_fails_to_take_it`, `only_words_of_the_person_hand_the_chat_over`,
  `a_talk_filed_under_another_agent_comes_back_with_its_own`,
  `a_mission_given_to_another_agent_gives_it_the_tasks_too`,
  `tasks_that_wait_take_the_model_picked_in_the_chat_since`.

To look at: `inbox::awaited` still ignores running task workers during a handover, and `lead_works_on` syncs model
and effort to `tasks.json` but not live plugin toggles.

## Controls show what the next message gets, and missing choices fall back
Ended, starting or woken sessions froze controls on stale values; models without the old effort broke restarts and
Councils; rejected choices went unsaid; Settings hid exact modes; image support and context fill stayed on model one.
- `Chat::works_on`, `Chat::agent` and `Session::shown` (sent to mirrors via `config_shown`) drive buttons, banners,
  defaults and menu limits; `takes_images` checks `Model::images`, and `reconfigured` clears context usage on model
  change (Claude re-queries `get_context_usage`).
- Drop unsupported efforts on model pick (`Chat::set`, `Choice::put`) and ignore them at open across all backends so
  chats and Councils start; `Session::tell_left_out` notes any asked model or effort the agent lacked.
- Settings › New missions names any mode outside its two halves, lights neither half, and lets either half reset the
  shown agent (`PresetEdit::Works`) while other agents already in that half keep their exact mode.
- Rejected: failing open on a missing effort (traps saved chats with no UI to clear it) and replacing New missions'
  two-way toggle with a five-way picker.
- Rule: `Chat::works_on`, `Session::shown`, `Session::tell_left_out`, `PresetEdit::save`, `Choice::put`.
- Tests: `what_is_picked_while_the_agent_is_gone_or_busy_is_shown`, `new_missions_say_the_exact_way_that_is_kept`,
  `what_is_picked_while_the_agent_reads_a_report_is_shown`, `what_the_agent_lacks_is_left_out_and_told`,
  `a_model_without_the_effort_of_before_opens_after_a_restart`,
  `whether_images_go_along_is_asked_of_the_model_in_use`, `how_full_the_context_is_goes_by_the_model_in_use`,
  `a_choice_for_all_and_by_name_goes_over_the_mode_and_the_depth`.

To look at: Codex leaves context usage blank after a model switch until the next turn's token update; Claude's
`set_model` clears effort locally without sending `apply_flag_settings`; menu limits (`shell/limits.rs`) scan only
open chats of the active workspace; `spawn_scouts` still passes `"low"` directly (safe while backends ignore it).

## Council Fix uses the agent of new missions
Clicking Fix on a Council finding always launched Claude even when Claude was disabled or absent.
- `Fix::made` starts `chat::default_provider_in` (the new-missions agent) and fails cleanly when no agent is enabled.
- Rejected: keeping Claude hardcoded or adding a separate Fix-agent setting.
- Rule: `kernel::council::fixes::Fix::made`. Test: `a_finding_is_fixed_by_the_agent_of_new_missions`.

To look at: `debate::configure_mode` still falls back to Claude when every enabled agent is blocked, and
`Fix::recheck` still uses `Start::default()`; debate seating with all enabled agents blocked stays open.

## Agent sessions list shows chat names and keeps cross-workspace scope
Host GraphQL `sessions` named chats by their first message, and the cookbook claimed an agent saw only its workspace
even though non-mission chats list every workspace.
- `session_snaps` returns `chat::entry_title` (first words only when unnamed); non-mission chats keep listing all
  workspaces, and `cookbook.md` now states this.
- Rejected: hiding other workspaces from non-mission chats, which would break cross-workspace coordination.
- Rule: `kernel::host::session_snaps`. Test: `agents_read_the_names_of_chats_and_first_words_where_there_is_none`.

## Small ones
- Menu jobs foot scopes with `a.ops_in(scope.id())` and drops the blank repo gap (`shell/jobs.rs`).
- `Session::try_now` clears waits in `State::Ended` and keeps wake intent (`session/limits.rs`).
- `Chat::set` updates `spec.mode` on ended sessions so `way_changed` arms or cancels waits (`session/limits.rs`).
- Agent picker heading says `Goes on now` while a limit is out (`chat/view/composer/agent.rs`).
- Start a Council form skips re-applying `who.put` once `self.checked` is true (`council/live/form/who.rs`).
- Git HTTPS account picker compares parsed host equality, not substring (`repos/repo_settings.rs`).
