# What a person can do

Each line is a thing a person can do or see, with the test that does it through the screen
(`cargo test -p detached-app --test all -- <test>`). It guards the ability, not its look or its place: a screen built anew
keeps every line of the old one. `make structure` fails when a named test is gone.

A new ability brings its line. A line leaves, and what its test asserts changes, only by the owner's word. The order is that
of [the screens](SCREENS.md).

## The window, search, machines

- The workspace, the search, a new mission, the terminal and the panel are always in one line over the window: `window::one_line_stands_over_the_whole_window_on_every_system`
- The menu folds away and stays as it was left: `window::the_menu_hides_and_comes_back_and_stays_as_left`
- Back goes to the page before: `window::the_menu_opens_pages_and_back_returns`
- The window opens where it was closed: `window_place::a_closed_window_opens_where_it_was`
- Another window opens on another workspace, and clicks and keys act in their own: `windows::a_new_window_takes_a_free_workspace_and_a_click_or_key_acts_in_its_own`
- A workspace opens in a new window from the list, which says what is open in another: `windows::the_list_of_workspaces_opens_one_in_a_new_window_and_says_which_has_its_own`
- All windows come back after a restart, each with its workspace, place and size: `windows::both_windows_come_back_after_a_restart_each_with_its_place`
- A window on another machine comes back there, and the page of machines leads to it: `windows::a_window_on_another_machine_comes_back_there_and_the_page_of_machines_leads_to_it`
- A shell goes on in another window when its own closes: `windows::a_shell_outlives_the_window_it_began_in_and_its_tab_goes_when_it_ends`
- An ask of another window's workspace waits on Home and opens in that window: `windows::an_ask_of_another_window_waits_on_home_opens_there_and_goes_when_answered_here`
- A notification leads to the window of its chat: `windows::a_notification_leads_to_the_window_of_its_chat`
- A window closes and its agents go on: `windows::a_window_that_closes_stops_no_agent_and_its_workspace_opens_in_the_other`
- A folder of repositories is added, those not wanted stay out: `repos::the_first_folder_makes_a_workspace_and_unticked_repositories_stay_out`
- Many found repositories are narrowed by typed words, the ticks stay: `room::many_found_repositories_are_narrowed_and_keep_their_ticks`
- A repository is cloned from a link: `repos::a_link_is_cloned_into_the_chosen_folder_and_its_page_opens`
- The tour is walked and started again from Help: `tour::restarting_from_command_and_help_settings_works`
- Search Everywhere finds files, branches, missions and pages: `search::search_everywhere_lists_what_it_finds_under_names_and_enter_on_a_branch_checks_it_out`
- Find Action runs an act by its name: `search::find_action_runs_the_chosen_one_and_reopens_at_the_top`
- Go to File opens a file by its name: `search::go_to_file_filters_moves_by_keyboard_under_a_resting_mouse_opens_and_ignores_case`
- Find in Files opens a match at its line: `search::find_in_files_opens_the_selected_match_at_its_line_and_keeps_the_text`
- The switcher goes to a mission or a chat, a closed one too: `session_chats::search_reopens_a_closed_chat_in_its_owner`
- Quick look goes through the files of a commit: `popups::quick_look_steps_through_the_files_of_a_commit_as_diffs_and_whole`
- Every control in sight is pressed by two letters: `keymap::labels_activate_the_visible_control_and_leave_text_input_alone`
- The keyboard shortcuts are found by name and by key: `popups::the_shortcuts_are_found_by_name_and_by_key_run_and_lead_to_their_settings`
- A notice of a failure stays until it is closed: `popups::action_toasts_stack_with_one_action_hover_pauses_and_failures_stay`
- Many notices show the last three and how many more there are, one button dismisses all: `room::many_notices_are_three_and_a_line_that_dismisses_all`
- A running fetch is seen in the menu and stopped there: `repos::the_bulk_buttons_count_while_a_sync_runs_and_start_no_second_one`
- Another machine is paired by the same words on both: `remote_pair::both_sides_compare_the_same_words_and_connect_once_both_said_yes`
- Files of another machine are read, changed and saved: `remote::pair_browse_edit_settings_and_reconnect_to_the_home_workspace`
- A mission starts on another machine: `remote::a_mission_starts_on_a_host_also_when_this_computer_has_no_agent`
- Another machine is updated and restarted from here: `remote_settings::a_machine_updates_and_restarts_after_a_yes`
- A port of another machine is opened here: `ports::ports_screen_forwards_bytes_shows_pill_and_survives_workspace_switch`

## Home and the menu

- A mission starts from words over the chosen repositories: `today::new_work_starts_in_the_chat_with_the_picked_repositories`
- Its branch and what that goes from are read before it starts and changed, for each repository: `today::branch::the_field_says_the_branch_and_what_it_goes_from_and_a_press_changes_both`
- The model and the effort are chosen before it starts: `today::home_picks_the_model_and_the_effort_with_the_menu_of_a_chat`
- What an agent asks is answered on Home, a key leads to where it waits: `today::an_ask_is_answered_in_place_and_the_key_goes_to_where_it_waits`
- A question takes several choices and own words: `today::a_question_takes_several_choices_and_own_words`
- What a task asks is answered under its whole question, from Home too: `today::answer_on_home_opens_the_field_under_the_whole_question`
- What works now, and what ended while one was away, stands on Home: `today::work_at_hand_and_news_follow_the_workspace`
- A chat that failed is started again: `today::a_failed_chat_restarts_from_its_card`
- Finished work joins the local main: `today::finished_work_for_the_local_main_is_merged_from_its_row`
- The menu shows first what wants the person: `rail::what_wants_the_person_stands_first_and_the_open_one_falls_once_left`
- The missions are filtered by what they do: `rail::filter_counts_keep_changed_and_open_rows_persist_and_show_empty_state`
- A mission tells how many of its tasks are done; a repository is taken out of it, those that are gone are dropped: `mission::menu::a_mission_tells_its_tasks_and_repositories_leave_it_from_its_menu`
- A mission is renamed: `window::a_mission_is_renamed_where_its_name_stands`
- The pages of the menu are put in order, the rest goes behind More: `menu::pages_go_behind_more_and_come_back`
- How much of the agents' limits is used stands in the menu: `shell_overview::the_menu_shows_a_saved_limit_and_hides_an_unsupported_backend`
- A workspace is switched, renamed and deleted: `repos::the_switcher_swaps_the_sidebar_a_rename_keeps_the_id_and_a_delete_leaves_the_projects`
- An update is offered: `update::an_offered_update_shows_at_the_foot_of_the_menu`

## Files and requests

- The files of the working tree, a branch or a commit are browsed: `files::explorer::a_branch_or_a_commit_is_browsed_and_the_way_back_is_one_click`
- A file is changed and saved: `files::viewer::a_working_tree_file_is_edited_and_saved_and_a_ref_file_is_read_only`
- What was typed and not saved outlives the app: `open_files::an_unprompted_quit_keeps_drafts_across_restarts_and_save_or_discard_clears_them`
- A file changed on disk meanwhile is offered: `open_files::a_change_on_disk_reloads_a_clean_buffer_and_is_offered_to_a_changed_one`
- Markdown is read with its code, diagrams and links: `files::viewer::markdown_previews_code_diagrams_anchors_and_links_and_source_sticks`
- A file is compared with its last commit: `files::viewer::show_diff_compares_a_file_with_its_ref_or_with_head`
- A file or a chat row is shown in Finder: `files::explorer::reveal_works_from_explorer_tree_tab_menu_chord_and_reports_errors`
- A request in a file is filled in and sent: `plugin_files::form::send_asks_for_all_that_is_missing_and_runs_what_it_needs_first`
- A mark in a file runs and its result opens: `plugin_files::marks_run_result_tabs_and_cancel_on_screen`

## Missions, their panel, History

- A repository is added to a mission: `sessions::a_mission_takes_a_repository_and_comes_back_from_history_with_its_file`
- Worktrees made elsewhere become a mission: `sessions::adopts_one_worktree_per_repo_and_keeps_the_name_editable`
- A worktree that is gone is made again: `mission::a_worktree_that_is_gone_is_made_again_from_the_mission`
- Changes are shown since the work began, since the last commit or against a branch: `files::changes::changes_are_since_the_work_began_or_since_a_picked_branch`
- Changes are compared with any commit that is typed; one that is not there says so: `files::changes::changes_compare_with_any_commit_git_finds_by_what_is_typed`
- How far a mission is behind its target is said, and its agent brings in what is new: `mission::the_panel_says_how_far_the_branches_are_behind_and_the_agent_brings_it_in`
- Many changed files, of a mission or of a merge request, are narrowed by typed words: `room::long_lists_of_files_are_narrowed_by_typed_words`
- What was looked through in Changes is ticked off: `mission::changes_keep_what_was_seen_and_send_notes_to_the_agent`
- Notes on changed lines are written, mended and removed, and go to the agent together: `mission::notes::notes_are_mended_taken_away_and_go_to_the_agent_as_one_message`
- A changed file opens in a tab of its own: `mission::notes::a_changed_file_opens_in_a_tab_of_its_own`
- Tasks are added, started and ticked off: `mission::tasks_are_added_started_and_ticked_off_in_the_mission`
- What each agent does and uses, what the agents write to each other and wait for, is seen; one is stopped: `mission::agents::the_agents_say_what_they_use_what_they_wrote_and_wait_for_and_one_is_stopped`
- CPU and memory of the lead are seen beside those of its workers, with the sum of the mission: `mission::agents::the_lead_says_what_it_uses_and_the_head_the_sum_only_while_it_is_looked_at`
- The Councils of a mission are seen, those that run first, and one is started over its branch: `mission::councils_have_a_section_of_their_own_with_a_plus`
- A failed check or a conflict is handed to the agent: `mission::a_failed_check_and_a_conflict_go_to_the_agent`
- The checks of all repositories of the mission are read: `forge::pipelines::the_checks_tab_says_the_worst_across_repositories_and_opens_its_runs`
- What other missions it conflicts with is said, on what line and in what order to merge: `sessions::the_mission_names_others_that_conflict_with_it_and_the_order_to_merge`
- A tab of the panel or an open file is moved along its strip by keys: `dock::a_tab_moves_along_its_strip_by_keys`
- A diff in Changes is dragged along its strip: `files::changes::changes_widens_with_tabs_folds_its_list_and_restores_width_on_close`
- An open file is dragged along its strip: `dock::an_open_file_is_dragged_along_its_strip`
- Two tools stand one under the other in the panel: `window::a_second_tool_stands_under_the_first_and_closes_before_the_panel`
- The panel takes the whole window and gives it back: `window::the_panel_takes_the_page_or_the_window_and_gives_it_back`
- Finish says what is left behind and keeps it: `mission::finishing_says_what_is_left_and_keeps_it`
- A mission of the past is found, read and brought back: `archive::missions_of_the_past_are_filtered_read_and_brought_back`
- A chat of the past goes on as a new mission: `archive::a_past_chat_goes_on_as_a_new_mission`
- A mission is deleted: `archive::archive_previews_then_deletes_a_session_keeping_a_dirty_one`
- A chat whose agent works is archived or deleted, the agent stops first: `session_chats::archive_and_delete_stop_the_agent_of_a_conversation_even_a_deaf_one`

## The chat

- A message is answered: `chat::a_message_is_answered_and_the_turn_ends`
- The agent is stopped, and with it what it left running: `chat::stop_ends_the_turn_and_the_command_it_sent_to_the_background`
- An agent that does not hear Stop is ended and its chat goes on: `chat::composer::stop_says_so_at_once_and_a_deaf_agent_loses_its_process_not_its_chat`
- The agent is restarted, one that works too: `chat::a_living_agent_restarts_from_the_menu_or_the_menu_says_why_not`
- Messages wait in a queue that is edited and emptied: `chat::composer::queued_edits_and_removal_undo_preserve_the_composer`
- What was typed and what waits in the queue outlives the app: `chat::standing::the_draft_and_the_queue_outlive_the_app_and_a_cut_off_turn_goes_on`
- So do their pictures and files: `chat::standing::pictures_and_files_of_the_draft_and_the_queue_outlive_the_app`
- The agent is chosen until the first message: `chat::composer::the_agent_is_picked_in_the_menu_until_the_first_message`
- The model, an older one too, and the effort are changed: `chat::composer::twenty_five_models_keep_composer_menus_without_scroll_and_effort_takes_two_clicks`
- How full the context is is always seen: `chat::composer::how_full_the_context_is_always_stands_in_the_box`
- Commands are found under `/` and files under `@`: `chat::composer::slash_suggests_commands_and_at_suggests_files`
- A picture goes with the message: `chat::attachments::a_pasted_image_becomes_a_chip_and_goes_with_the_message`
- An act of the agent is allowed for good, or let go with a Stop: `chat::asks::a_permission_prompt_is_answered_or_goes_with_a_stop`
- An ask is reached and allowed once with the keyboard alone: `chat::keys::an_ask_is_reached_and_answered_with_the_keyboard_alone`
- A question is answered by a digit, a permission by no single key: `chat::asks::a_digit_answers_a_question_but_never_gives_a_permission`
- On macOS an ask is answered over other apps while the window is away: `ask_window::a_permission_is_given_in_the_window_and_it_goes`
- A no says what to do instead: `chat::asks::asks_come_one_at_a_time_and_a_no_can_say_what_to_do_instead`
- What a worker asks is answered in the lead's chat: `chat::asks::a_workers_ask_shows_in_the_leads_chat_and_is_answered_there`
- The steps of a turn unfold to what they gave: `chat::transcript::a_turn_s_work_is_one_line_that_opens_to_steps_and_a_step_to_its_output`
- An answer is copied whole or in part: `chat::transcript::a_part_copies_itself_or_the_whole_answer_and_a_quote_copies_clean_text`
- The files go back to where they were before a turn, and forth: `chat::transcript::a_turn_s_changes_open_their_diff_and_the_files_go_back_and_forth`
- Words are found in a chat: `chat::find::find_goes_through_what_was_said_and_opens_folded_work`
- A limit that is out says when the chat goes on: `chat::standing::a_limit_that_is_out_says_when_the_chat_goes_on`
- Another agent takes over while a limit is out: `chat::standing::another_agent_goes_on_while_a_limit_is_out`
- A chat held by a limit is tried again at once: `chat::standing::a_limit_that_is_out_says_when_the_chat_goes_on`
- An answer cut off by a limit of its length says so and goes on: `chat::standing::why_an_answer_is_not_whole_outlives_the_app`
- An agent that has crashed says why and is resumed by a message: `chat::a_crash_says_why_and_the_next_message_resumes`
- The chat goes on in a terminal and comes back: `chat::continuing_in_a_terminal_uses_the_chat_folder_and_imports_new_turns`
- A chat that needs the person says so when the window is away: `chat::history::a_chat_that_needs_you_while_the_window_is_away_notifies_and_the_notice_shows_it`

## Repositories, log, branches, diffs

- Every repository shows its branch and what is to pull, push and commit: `repos::the_page_lists_repositories_by_folder_with_their_state`
- All repositories are fetched and pulled at once: `repos::fetch_all_and_pull_all_report_per_repo_and_the_diverged_repo_is_left_as_it_was`
- Branches gone from the servers are forgotten, new repositories are found: `repos::menus::the_menu_of_the_page_forgets_gone_branches_and_finds_new_repositories`
- A repository is compared with its main branch: `repos::menus::a_repository_is_compared_with_its_main_branch_from_its_menu`
- A branch is made, checked out and deleted: `repos::the_branches_of_a_repository_are_made_checked_out_and_deleted_on_its_tab`
- The branch of a mission is merged into the local main from its menu, or says why it cannot now: `mission::the_branch_at_the_foot_of_a_mission_offers_its_merge`
- A worktree is made and removed: `worktrees::the_worktrees_page_creates_a_worktree_with_its_recipe_and_removes_it`
- Changes are put aside when another branch is checked out over them: `repos::checkout_over_conflicting_local_changes_keeps_the_stash_and_names_it`
- The log is searched by words: `history::text_matches_the_message_case_insensitively_and_hides_the_graph`
- The log is narrowed to the commits of a path: `history::the_path_filter_lists_the_commits_touching_it_and_keeps_the_graph`
- A commit shows its message and files: `history::one_commit_shows_its_message_fields_and_files`
- Two commits are compared: `history::comparing_selected_revisions_uses_both_exact_commits`
- The history of a file is read: `history::file_history_opens_the_log_on_the_shown_files_path`
- The history of chosen lines is read: `history::line_history_from_the_editor_omits_changes_to_other_lines`
- A diff is walked from change to change: `files::the_readme_diff_starts_on_its_first_change_and_steps_with_f7`
- A diff stands side by side or in one column: `files::unified_is_remembered_and_a_forced_side_by_side_ignores_it`

## Merge requests, pipelines, issues

- A merge request is made from the branch: `forge::creates_an_mr_from_the_current_branch`
- Merge requests are listed, filtered and searched: `forge::the_list_filters_searches_and_polls_every_60_s`
- A merge request is commented, approved and merged: `forge::mr_page::gitlab_overview_comment_approve_squash_merge`
- Lines of a merge request are commented: `forge::mr_page::gitlab_line_comments_go_under_their_lines_and_into_activity`
- Threads are answered and resolved: `forge::mr_page::replies_and_resolves_a_gitlab_thread`
- A pipeline is run with its variables, a job is tried again: `forge::pipelines::gitlab_pipelines_jobs_retry_and_run_with_variables`
- The log of a job is followed while it runs: `forge::pipelines::gitlab_job_log_colours_follows_and_stops`
- The log of a failed job shows only what failed: `forge::pipelines::the_log_of_a_failed_job_shows_only_what_failed`
- Work starts from an issue: `jira::add_jira_account_list_issues_open_create_branch_and_start_chat_with_brief`
- Issues are moved over their board: `jira::jira_board_columns_keyboard_drag_context_menu_unmatched_and_filters`

## Council, terminal, processes, usage

- A Council starts and its findings are read: `council::live::a_live_review_starts_from_the_council_app_and_ends_with_a_verified_card_whose_images_are_links`
- A finding is put off, taken up again or dismissed: `council::live::a_live_finding_defers_reopens_and_is_dismissed_and_the_loop_runs_its_next_round`
- What a Council found is mended by an agent: `council::fix::a_fix_from_its_card_asks_first_shows_its_commits_merges_and_an_untrusted_subject_gets_no_fix`
- Who takes part in a Council is seen before it starts: `council::live::the_who_step_follows_the_mode_and_a_budget_is_checked_without_a_recheck`
- The agent, the model and the effort are chosen for everyone in a Council and for one, and are remembered: `council::live::who_takes_part_is_chosen_for_all_and_for_one_and_the_next_form_remembers_it`
- Commands run in a terminal: `terminal::a_terminal_tab_runs_what_is_typed`
- Terminals stand side by side and have names: `terminal::terminal_tabs_show_for_several_split_side_by_side_and_name_by_command_folder_or_manual`
- Words are found in a terminal: `terminal::terminal_find_counts_steps_over_scrollback_and_restores_focus`
- A process is started, watched and stopped: `processes::a_defined_process_runs_to_ready_stops_and_another_shows_its_exit_and_error`
- What the agents used is read by period and saved as a table: `usage::quota_line_opens_usage_screen_filters_periods_and_exports_csv`
- The docs of a repository are listed and searched: `docs::docs_search_filters_rows_and_page_fits_wide_and_narrow`

## Settings

- A page of Settings is found by its name: `settings::settings_nav_moves_with_j_k_filters_pages_and_traps_focus`
- An agent is installed, updated and rolled back: `agents::the_agents_page_installs_updates_and_rolls_back_codexs_adapter`
- An agent is logged in: `agents::a_login_runs_on_the_page_and_goes_once_it_worked`
- What the agent may do without asking is chosen for new missions: `settings::how_new_missions_work_is_one_answer_for_every_agent`
- An "always" is taken back: `settings::an_act_that_asks_is_let_through_and_an_always_is_taken_back`
- An account of a forge is added and checked: `repos::an_account_saved_with_a_token_is_checked_against_the_forge_and_a_bad_token_fails`
- A shortcut is changed: `keymap::recording_rejects_a_conflict_and_replaces_the_active_shortcut`
- A theme is chosen: `theme::another_theme_is_chosen_and_kept_across_a_restart`
- Light or dark is chosen, or goes with the system: `theme::the_mode_forces_light_or_dark_and_system_follows_the_window`
- The size of the text is chosen: `theme::text_size_persists_and_shortcuts_work_in_an_input`
- The background is chosen: `window::the_background_is_chosen_at_the_foot_of_the_menu`
- A plugin is added and updated: `plugins::add_from_git_form_installs_and_updates_from_a_local_repo`
- The values a process or a terminal gets are kept: `processes::the_env_profiles_page_keeps_values_in_the_store_and_names_in_settings`
- What went wrong in the app is read, copied and cleared: `events::an_error_lands_in_the_settings_log_survives_restart_copies_and_is_cleared`
- The version of git that Detached runs is seen: `update::the_page_names_the_git_it_runs`
- A restart for an update names first what it ends: `update::restart_now_names_the_live_chats_and_shells_first`
- An update is installed by the restart: `update::restart_now_installs_the_package_and_a_failure_shows_on_the_page`
