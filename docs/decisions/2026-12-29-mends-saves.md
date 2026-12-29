# Saves keep newer changes and what a person chose

2026-12-29

To look at: None of these mends or tests were run on Linux or Windows yet.
To look at: Unticking a workspace's only repository on Today is left unmended (`Field::follow` re-picks it) because
`a_mission_that_cannot_be_prepared_says_why` clicks it while ticked and expects it to stay ticked. May that click go?

## Process changes check what they started from

Saving an open Edit form overwrote a newer command and brought back old agent access; an agent's `define` cleared
fields it left out (folder, environment profile, ready pattern) and titled the card "Define". Now `Edit::Save` carries
`was`, and `processes::change` refuses under the store lock with "changed meanwhile" (keeping the form open) unless
only agent access changed, which applies onto the latest definition. Older 0.11.3 clients send no `was` and save as
before. An agent's `define` keeps omitted fields from the existing process, clears one only on empty text, titles the
card "Change" with only differing fields, and saves through `processes::change`.
Rejected: silently overwriting; refusing an access switch when the command changed; making agents resend every field.
Rule: `processes::change`, `proc::define::merged`, `proc::define::card`.
Tests: `person processes::a_process_changed_meanwhile_is_not_written_over`,
`core a_change_is_refused_over_a_newer_definition_but_access_is_set_on_it`,
`kernel owner_asks::an_agent_s_change_of_a_process_keeps_what_it_leaves_out`.

## Environment edits keep variables added meanwhile

Saving an open environment form deleted variables saved elsewhere meanwhile (taken new names are already refused by
`secrets::save_in`). The form sends `was` (the opened names); `secrets::save_over` keeps variables not in `was` and
drops removed ones (0.11.3 sends no `was`). Merging fits because masked values never return to the form to compare.
Rejected: refusing the whole save on conflict (would force retyping masked values).
Rule: `secrets::save_over`, `EnvEdit::save`.
Tests: `person processes::a_value_saved_while_a_form_is_open_stays`,
`core a_new_environment_replaces_none_and_an_unclear_one_is_refused`.

## Repository trust edits one field at a time

Toggling "Include forks" and saving "Trusted remote" quickly undid one of them because each control sent the whole
`TrustSetting` as last drawn. Controls now send `TrustPart` (`Trusted`, `Forks`, or `Remote`), applied to what is
stored under lock; turning trust off keeps `forks` and `remote` for when it turns back on. Protocol level is 2 for
`TrustPart`, and `Scope::edit_settings` folds it to a full `Trust` for 0.11.3 (level 1) hosts.
Rejected: queueing whole-struct saves on the client (still races across two windows or machines); dropping 0.11.3.
Rule: `TrustSetting::with`, `DefaultEdit::whole`, `ExceptionEdit::whole`, `Scope::edit_settings`.
Tests: `core one_thing_of_the_trust_leaves_the_rest`,
`person settings::two_quick_changes_of_what_agents_may_do_both_stay`.
To look at: Against a 0.11.3 host, two quick trust edits still send whole structs and can race until the host updates.

## Untouched agent path fields follow newer settings

Leaving an agent's path field in a stale page or second window overwrote or erased a path set elsewhere. Each field
keeps the saved text it was filled with (`filled`); `Page::set_path` saves on blur or Enter only if the text differs
from `filled` and what is saved, and `Page::fill_paths` refills unfocused untouched fields when settings change.
Rejected: saving on every keystroke (writes half-typed paths and rescans); rebuilding fields on render (loses focus).
Rule: `Page::set_path`, `Page::fill_paths`.
Test: `person agents::a_path_set_elsewhere_stays_when_one_leaves_its_field`.

## Usage exports number collisions instead of overwriting

"Save as CSV" replaced an earlier export of the same period and grouping in the chosen folder without warning. It now
writes via `store::fresh` (`store::under_free_name`, shared with `report::publish`), which uses `persist_noclobber`,
numbers taken names `... (2).csv`, and names the written file in the notice.
Rejected: a system Save dialog with dates and machine in the name (an old test expects a folder picker).
Rule: `store::under_free_name`, `store::fresh`, `UsageView::export`.
Test: `person usage::a_table_saved_again_leaves_the_earlier_one`.
To look at: The filename still lacks dates and machine, and relies on `(2)` numbering; switch to a Save dialog if the
folder-picker test may change.

## Port forwards save the wished port and keep failed ones

When a saved local port was busy once, falling back to a random port overwrote the saved port for good, and saving any
forward dropped other forwards that failed at startup. `Entry` now keeps `wish` apart from the bound `local` port
(`local == 0` keeps its first bound port as `wish`); `Forwards::saved_for` saves `wish` for every entry including
`Failed` ones, and startup restore never writes ephemeral fallbacks back to `settings.json`.
Rejected: omitting failed restored forwards on save; refusing ephemeral fallback when the wished port is busy.
Rule: `Forwards::saved_for`, `Forwards::start_inner`.
Test: `ports::saved_forward_comes_back_after_restart_and_falls_back_when_port_is_taken`.

## Remembered pipeline variables go out only with a value

Variable names recalled from the last pipeline run went out as empty strings, overriding GitLab defaults, and keys
kept outer spaces. `RunVariable` marks recalled rows (`kept`) as "Not sent while empty" and `Pipelines::start` skips
them while empty; added rows still allow an intentional empty value, and `RunVariable::name` trims every key.
Rejected: dropping all empty variables (blocks intentional empty values); stopping variable-name memory.
Rule: `Pipelines::make_var`, `Pipelines::start`.
Test: `person pipelines::a_variable_of_the_last_run_goes_out_only_with_a_value`.

## Merges start from what the request asks on the server

GitLab's `squash` and `force_remove_source_branch` flags were never read, so merging from Detached overrode them with
app defaults. Both are now read into `MergeRequest`; `MergeRequest::method` decides the default method for both the
merge sheet and an agent's merge (squash when asked and allowed, else the project's default). Branch deletion starts
from the request's flag in the sheet, and for agents also applies `forge.deleteSourceBranch` (recorded in
`docs/decisions/2026-12-17-agent-forge.md`).
Rejected: omitting merge flags so GitLab decides (the sheet would hide it); separate rules for people and agents.
Rule: `MergeRequest::method`, `MergeWidget::deletes`, `prepare::merge`.
Tests: `person reviews::a_request_is_merged_as_its_author_asked`,
`kernel forge_ops_run_against_the_fake_and_merge_waits_even_in_full_mode`.

## Agents respect owner titles and name who named a mission

An agent's `title` overwrote a chat title given by a person, and an agent renaming a mission it had named itself was
wrongly told the owner named it. `chat_index::Entry` adds `by_agent`; `chat_index::retitle_by_agent` allows retitling
only when untitled or `by_agent` is true, treating any other title (including 0.11.3 titles) as the owner's.
`sessions::naming::retitle` records `by_agent` too so a second rename says "You named this session; keep its name."
Rejected: letting agents overwrite pre-upgrade chat titles; stopping agents from retitling chats they titled.
Rule: `chat_index::retitle_by_agent`, `sessions::naming::retitle`.
Tests: `core an_agent_titles_a_chat_until_its_owner_does`, `person chats::a_chat_a_person_named_keeps_its_name`,
`core a_mission_is_named_once_and_never_over_the_owner`.
To look at: Agent chat titles saved before this version have no `by_agent` flag and are now locked as owner-named.
To look at: Letting an agent rename a mission it named itself was left out against `2026-12-03-mission-name.md` and
its test; decide whether missions should match chats here.

## Private file overwrites keep the old text in the trash

An agent saving a private `.http` file outside git replaced an existing file of the same name without keeping a copy.
`RepoStore::write_private` now copies non-empty differing text into the store's `trash` before the atomic write.
Rejected: overwriting unversioned private files with no recovery copy.
Rule: `RepoStore::write_private`.
Test: `core a_private_file_written_over_leaves_its_old_text_in_the_trash`.
To look at: Refusing an agent's overwrite unless `replace` is passed is left open because `agents_send_and_save` saves
over `login.http` and expects success; decide whether that call should refuse on a taken name.

## Small ones

- Terminal rename (`rename::commit`): save only on change (`terminals::a_name_one_only_looked_at_is_not_given`).
- Window `Keeper::save`: wait for gone display (`the_saved_place_waits_for_its_display_through_any_number_of_moves`).
- Model prices: keep `written` in `usage/settings.rs` (`usage::a_price_set_elsewhere_shows_beside_ones_own`).
- Re-pairing (`on_approved`): keep known host name (`pairing::a_new_code_leaves_a_machine_the_name_one_gave_it`).
- Panel `set_place`: keep `awaited` when `hidden` stays (`a_look_into_the_chat_does_not_keep_the_first_changes_away`).
- `toggle_chat_alone`: hide narrow menu; restore only `MenuWas` (`the_chat_alone_brings_back_only_what_was_there`).
- Folding split (`kit::frame::split`): restore drag start size (`a_side_that_folds_keeps_the_size_it_had`).
- Council (`Council::read_items`): track text in order so a tool call reports the words spoken before it.
To look at: Rapid edits to two columns of one model's price over a remote link still send full `ModelPrice` structs
without queueing, so an earlier write arriving late could still overwrite the other column.
To look at: `Keeper::save` has only a unit test (UI tests cannot switch displays), and moves on a fallback display
are not saved until restart if the external monitor never returns.
