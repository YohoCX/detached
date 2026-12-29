# Mends across files, agent tools, missions, HTTP forms, plugins and settings

2026-12-29

## Non-UTF-8 files and symlinks stay read-only `Content::Text`

Non-UTF-8 files and symlinks in repos opened with Edit on, replaced bad bytes with U+FFFD, failed every save, and
could show byte changes as `Unchanged`. They stay `Content::Text` with `fixed: Some(reason)`: `FileView` hides Edit
and Save, shows the reason, and keeps unsaved drafts open. Line diffs and conflicts still work; only equal U+FFFD
sides with `fixed` fall back to `Sides`. Rejected: new `Content` variants (breaks older builds, drops line diffs) or
`Binary`. Rule: `git::diff::{classify, worktree}`, `git::patch::file_patch`, `FileView::can_edit`.
Tests: `person files::non_utf8_and_symlinks_open_read_only_without_edit`,
`core git::patch::tests::non_utf8_byte_changes_are_not_reported_as_unchanged`.
To look at: `app::files::content::describe` calls any `fixed: Some(_)` "Not UTF-8" even for a symlink; checking
`fixed` only on `right` lets non-UTF-8 -> literal U+FFFD UTF-8 still report `Unchanged`.

## Tool schemas follow `Identity::can` and acts refuse unknown fields

Agents saw forbidden acts (`report_*` and `assemble` in plain chats, worker acts in drafts), and misnamed fields on
twelve acts were silently dropped and ran the wrong act. `schema::tools(role, can)` intersects one list per role with
`Identity::can`, adds read-only `Role::Draft` (no actions or plugins), drops reports from chats, and limits `assemble`
to sessions and missions. All `Act` structs deny unknown fields (via `RawCouncilAct` keeping legacy `budget`), and
`watch_in` refuses combining `process`, `pipeline` and `stop`. Rejected: refusing `council.budget` (breaks older
agents); separate per-role builders. Rule: `host::schema::tools`, `host::server_for`, `host::actions`, `watch_in`.
Tests: `kernel session::tests::host_actions::host_tools_offers_only_what_the_chat_may_do`,
`core host::tests::unknown_fields_are_refused_by_name_on_every_act`,
`kernel inbox::tests::watch_refuses_both_process_and_pipeline`.
To look at: `Identity::can` (`session/open.rs`) and `*_LIST` (`host/schema.rs`) still live in two places, and
`schema::tools` keeps the full role description even when `can` narrows the action list.

## Agents toggle MR draft or open state without asking and can stop watches

An agent that opened a draft MR could not mark it ready, close or reopen it, or list and stop stale watches. `ForgeOp`
adds `set_draft`, `close_mr` and `reopen_mr` via `prepare::change` into `Prepared::Mr`; `detached_read` adds `watches`
and `WatchAct` adds `stop`. These MR changes stay off the always-ask list because each is easily undone (like `open_mr`
and `comment`), and skip `Session::acted` so 0.11.3 still reads synced chats. Rejected: guarding like `merge`; inline
diff comments now. Rule: `kernel::forge::prepare::change`, `kernel::forge::act`, `kernel::inbox::watch::stop_watch`.
Tests: `kernel session::tests::host_actions::forge_ops_run_against_the_fake_and_merge_waits_even_in_full_mode`,
`kernel host::tests::watches_can_be_listed_for_the_asking_session_and_stopped`.
To look at: confirm keeping these off the always-ask list (the earlier plan grouped them with `merge`) and omitting
the chat `acted` row; inline diff comments from agents remain unexposed.

## Mission naming waits for ready worktrees and tracks new branches

Unfinished worktrees caused failing naming nags; non-ASCII titles skipped branch renaming; slashes in titles failed
ref checks; `free_branch` missed non-origin remotes and non-`feature/` conflicts; renamed branches missed `made.json`.
Now `waiting()` returns `Ok(None)` until all non-removed members are `Ready` (retitling still works), non-ASCII
titles without `branch` ask for English words, only an explicit spaceless `branch` keeps `/` literal, `free_branch`
checks every remote and prefix, and `Record::branch` records before renaming. Rejected: keeping placeholder branches
or re-naming issue missions. Rule: `naming::{waiting, name_branch}`, `beginning::free_branch`, `Record::branch`.
Tests: `core sessions::naming::tests::*`,
`core sessions::beginning::tests::free_branch_avoids_any_remote_and_any_prefix_conflict`.
To look at: issue missions with a preset branch still keep `# KEY: ...` without asking the agent; `Record::branch`
writes before `git branch -m` and does not prune the entry if the rename rolls back.

## Form variables edit raw `source` and keep file/request scopes apart

Opening a variable over 500 chars or with `{{refs}}` in Fill loaded its cut, expanded label and overwrote the real
value on Save; editing `@name` wrote a shadowed env copy; `request.variables.set` on one card hid missing names on
others. `Variable` carries raw `source` (up to 512 KB, none for secrets or larger values): `Fill` edits `source`,
opens oversized values blank, saves only changes, and offers "Edit in file" for file vars (`from`). `Request::own`
stays scoped to its request in `read::unfilled`, and `Form::variable` marks it made only if no request lacks it.
Rejected: raising the 500-char cap; auto-editing `@name`. Rule: `files::form::variable`, `Form::variable`, `Fill`.
Tests: `person forms::fill_keeps_long_and_referenced_values_intact_and_does_not_save_file_vars_to_env`,
`plugins-native http::tests::request_variables_stay_scoped_to_their_own_request`.
To look at: variables set by another file's `client.global.set` arrive with `from: None`, so Fill still opens an
input and writes to env/memory where `kept` overrides it; values over 512 KB open blank with no size notice.

## Broken env files block agents while people can still send plain requests

A plain request needing no environment failed when `http-client.env.json` was broken, and variables in body file
paths were asked for but never filled. Without a chosen environment or scripts, `run::send` and `host::send` defer
the env error and show it only if a lookup fails; agents are still refused upfront so unreadable secrets cannot leak.
`run::body_name` fills body file paths before `body_path` checks the repo boundary and refuses secrets in paths.
Rejected: letting agents send with a "sent without hiding" notice. Rule: `http::run::{send, body_name}`,
`plugins::host::send::Host::send`. Tests: `http_body_file_path_fills_variables_and_refuses_secrets_and_escapes`,
`core plugins::host::tests::plain_http_request_sends_despite_broken_env_file_for_person_only`.
To look at: a person sending a plain request with a broken env file gets no warning that secret redaction was skipped;
requests with scripts still fail upfront even if the script reads no env variable.

## Trackers pin new runners, expand `{plugin_dir}` safely, and keep their cwd

Trackers bypassed `uvx`/`npx` version pinning and expanded `{plugin_dir}` by string replace, breaking Windows and
non-UTF-8 Unix paths. `check_runner` now runs for `[tracker]` in `plugin check` and `manifest_to_install`, while
`plugins::load` keeps already-installed unpinned trackers working with a Settings warning. `Cmd::Tracker` uses
`expand_plugin_dir` but stays out of `daemon` so trackers keep checkout `cwd`. Rejected: failing `plugins::load` on
upgrade; putting `Cmd::Tracker` in `daemon`. Rule: `validate::manifest_to_install`, `tracker_warning`, `plugins::run`.
Tests: `core plugins::tests::a_new_tracker_pins_its_version_and_an_installed_one_works_on`,
`person plugins::an_installed_tracker_plugin_without_a_pinned_version_warns_and_keeps_working`,
`core plugins::tests::a_tracker_runs_in_the_checkout_by_the_real_path_of_its_folder`.
To look at: installed unpinned trackers stay runnable until replaced; `Cmd::Source`, `Cmd::Tui`, `Cmd::Schedule`,
`Cmd::Install` and `Cmd::Teardown` in `plugins/run.rs` still expand `{plugin_dir}` by string replace.

## Search masks filter after `.gitignore` with one matcher everywhere

Mask `src` found nothing in the tree yet matched `src/` at a commit, `*` pulled ignored files in, and `src/*.rs`
crossed subfolders at a commit. One `Mask` (`only` and `not` `Gitignore` sets, stripping `./`, `!` always winning)
now filters paths in `worktree`, `regex_at_rev` and `at_rev`, and `git grep` runs without pathspecs. Rejected:
`ignore` walker overrides (beat `.gitignore`) and git pathspecs (different globs). Rule: `core::search::find::Mask`.
Test: `core search::find::tests::masks_match_the_same_in_the_tree_and_at_a_rev_and_respect_gitignore`.
To look at: `at_rev` without pathspecs scans all tracked files before filtering in Rust, which may slow narrow folder
masks on huge repos; making `!` always win changes queries that relied on override order.

## Settings validation covers app-owned blocks and spares broken `remote_hosts`

Corrupting `remote_hosts`, `remote_relays`, `forge` or `appearance` dropped them silently on startup, and `Hosts::save`
could overwrite broken `remote_hosts`. `Settings` adds `invalid::<T>`, checks `forge`/`appearance` (keeping
`"panels"`), and `kernel::settings::Settings::check_block` lets `app::remote` warn on `remote_hosts`/`remote_relays`
while `Hosts::save` skips invalid writes. Rejected: remote types in `core`. Rule: `invalid_blocks`, `check_block`,
`Hosts::save`. Tests: `core settings::tests::malformed_forge_and_appearance_blocks_are_reported`,
`app remote::hosts::tests::malformed_remote_blocks_warn_and_keep_saved_hosts`.
To look at: validation stays opt-in per caller rather than hooked into `Settings::block`, so new blocks can be missed;
obsolete `"panels"` stayed in `invalid_blocks`.

## Windows owner pipe retries 2 seconds without joining in `Drop`

Fast relaunch or update restart on Windows could fail while the old process closed its pipe. `windows::listen` now
retries `CreateNamedPipeW` every 20 ms for 2 s on `PermissionDenied` while `WaitNamedPipeW(..., 1) == 0`, matching
`unix::listen`, and frees the security descriptor on error. Rejected: joining the accept thread in `Drop` (can stall
exit). Rule: `core::owner::windows::listen`. Test: Unix parity in `core owner::` only (Windows code did not run here).
To look at: `#[cfg(windows)]` code was not compiled or tested here — run Windows CI first, and check whether a
momentarily busy live owner makes `WaitNamedPipeW(..., 1) == 0` sleep-retry for 2 s.

## Small ones

- Keymap upgrade: dropped live `panel.council` from `upgrade::MOVED`, guarded in `actions::tests::ids_are_unique`.
- Fork MRs: `core::forge::push_source` rejects `source == target` only when `p == project`, matching `open_mr`.
- Plugin catalog: `plugins::catalog` now reuses `adapters::verify::{save, stored, stored_with_key}` for `.minisig`.
To look at: old `data/plugins/catalog.json` caches without `.minisig` read as `None` until the next online fetch.
- Plugin check: added `"icon"` to `TAB` in `plugins::check` so tab icons validate (parallel key lists still remain).
- Check summary: shared `processes::gate::is_failure` strips `" 0 fail"` in both `failed_lines` and `summarize`.
- ANSI stripping: shared `core::ansi::escape_len` cleans OSC ST hyperlinks and charset escapes in forge/process logs.
- HTTP `$shared`: `plugins::host::env::load_all` merges `$shared` into `""` when no named environments exist.
- Groups: kept as a chat and its workers (no `Join` added); updated `cookbook.md`, `schema.graphql` and `inbox.rs`.
- Cookbook & schema: added `pipeline` to `retry_job`, fixed `same_as` (`ref` -> `id`), listed git-changing acts.
