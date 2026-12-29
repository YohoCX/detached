# Guards on host reads, actions, read-only repositories, and forms

2026-12-29

## Restricted agents cannot read trackers, usage, or unscoped forge data

Untrusted, verifier, draft, subject-scoped, and Council participant agents could read private Jira and plugin tracker
issues, spawn tracker plugin processes, read machine-wide usage, and fetch arbitrary forge issues or pipelines via
`detached_read`, even though `host::snapshot` already denied them workspace plugins (`plugins_ws: None`).

- One guard `Ctx::tracker` in `crates/kernel/src/host/exec/rows.rs` checks `snap.plugins_ws` and returns an error for
  all six tracker/Jira queries plus `TrackerIssue.transitions` and `TrackerProject.issueTypes`. `Query.usage` applies
  the same `plugins_ws` check.
- `Ctx::repo_issue` and `Ctx::repo_pipelines` in `crates/kernel/src/host/exec/forge.rs` return null/empty when
  `snap.subject_mr` is set, matching `repo_mr`.
- Normal chats and mission agents keep `plugins_ws: Some(...)` and read trackers, usage, and forge data as before.

Rejected: returning silent empty lists for tracker queries (an explicit error matches `core.is_none()` and tells the
agent the source is unavailable); adding a separate `tracker_access` flag on `Snap` (would duplicate `plugins_ws`).

Watched by: `kernel::host::tests::restricted_identities_cannot_read_trackers_usage_or_unscoped_forge`.

To look at: A subject-scoped agent reviewing a forge issue (rather than a merge request) gets `null` from `repo.issue`
because `subject_mr` carries only an MR number; if such agents ever need `detached_read` instead of their task brief,
`subject_mr` will need to carry an optional issue number too.

## Actions check availability before running

Keyboard shortcuts bypassed `register_when` and `register_with_context`, so pressing `file.edit` on a read-only
markdown file broke preview and changed the markdown preference, and `session.rename` on Main yanked pages silently.

- `actions::run` and `actions::dispatch` in `crates/app/src/actions.rs` now evaluate `disabled(Some(window), cx)` first.
  `run` returns `false` when disabled; `dispatch` shows `<title>: <reason>` unless the entry is a silent stand-in.
- `actions::register_silent` registers the seven file/diff stand-ins (`files::viewer::STAND_INS`) at boot and in each
  `Viewer`, so unbound editor keys like `Cmd+S` stay quiet while still showing unavailable in Find Action.

Rejected: keeping every disabled shortcut silent (hides why an explicit shortcut like Rename did nothing); returning
`Result` from `actions::run` (`dispatch` is the user-facing path and other callers only need `bool`).

Watched by: `app::actions::tests::run_skips_disabled_actions` and `person::keys::disabled_shortcuts_do_not_run`.

To look at: Any shortcut outside `STAND_INS` whose `register_when` predicate returns `false` now shows a
`<title>: Unavailable in this view` notice instead of failing silently.

## Typed ask fields validate before leaving the form

Typing non-boolean or non-numeric text into an ACP form elicitation showed the card as accepted while the ACP layer
silently declined the whole form.

- `Question` carries `#[serde(default)] kind: AnswerKind` (`Text`, `Bool`, `Int`, `Num`) with `AnswerKind::invalid` in
  `crates/core/src/backend/ask.rs`, filled from ACP schemas in `crates/acp/src/elicitation.rs`.
- Chat questions (`ChatView::question_error`, `ChatView::answers`), Home/mission ask cards (`Picked::invalid`,
  `Picked::words`), and `Session::answer_questions` all validate with `AnswerKind::invalid`, showing an inline error
  line and keeping the user on the form until the input is valid.

Rejected: letting the form submit and surfacing a decline error afterward (the ask is already gone on the agent side so
the user cannot correct a typo).

Watched by: `person::asks::a_typed_question_keeps_an_invalid_answer_in_the_form`.

To look at: Wire compatibility is preserved by `#[serde(default)]`, but a remote host running an older build sends no
`kind`, so typed forms from an older host fall back to `Text` until that host updates.

## Read-only repositories take no branch switches or prunes

Branch switchers, Search Everywhere, and VCS actions let people prune or check out branches in read-only repositories,
and tool actions like Log or Run pipeline appeared enabled in an empty workspace and silently did nothing.

- One check `repos::writable_in` in `crates/app/src/repos/mod.rs` guards `checkout_in` and `prune_in`, showing
  `<name> is read-only`.
- `dock::with_active_writable_repo` and `CheckoutPicker`'s `writes` flag skip read-only repositories for checkout,
  create/delete branch, and prune; `Palette::load_branches` filters out read-only repositories.
- `Item::DockApp` in `crates/app/src/search/palette/items.rs` carries its action's `disabled` reason, and
  `pipeline.run` in `crates/app/src/forge/mod.rs` uses `register_when`.

Rejected: filtering only in UI pickers without guarding `checkout_in` and `prune_in` (would leave direct calls open).

Watched by: `person::knowledge::read_only_and_empty_workspace_guards_hold_in_search_and_vcs`.

To look at: When focus is on a read-only repository and another writable repository exists in the workspace,
`vcs.checkout` or `vcs.prune` skips the focused read-only repo and acts on the writable one (or opens the picker)
rather than stopping with a read-only notice.

## Disabled controls explain why and Council controls match live state

Send, Council header buttons, Worktrees New worktree, and MR Submit review either turned grey with no reason or stayed
clickable and silently did nothing; Council Cancel was hidden during `Phase::Preparing`, while Retry stayed live after
the stage or rebuttal round moved on and inactive RPC actions returned `Ok(())`.

- Shared `ChatView::send_blocked` in `crates/app/src/chat/view/outgoing.rs` guards `send`, `give`, Composer Send (via
  `Composer::tip`), `Update them`, and Tell `Send`; non-busy disabled buttons across chat, Council list/live,
  Worktrees, and MR overview use `.grey(Some(reason))`.
- `crates/app/src/council/live.rs` shows `Cancel` in `Phase::Preparing | Phase::Running` and gates `Retry` on
  `Council::can_retry` (`crates/kernel/src/council/live/health.rs`). `Council::cancel`, `resume`, and `retry` return
  `bool`, and `crates/kernel/src/calls/council.rs` turns `false` into an error.

Rejected: a single cross-crate guard abstraction for both actions and buttons (`.grey` already exists in `kit` and busy
states stay plain `.busy(true)`); returning `Result` from `Council::cancel`/`resume`/`retry` (internal callers ignore
it, while the call handler needs the error).

Watched by: `person::composer::offline_and_paused_send_controls_explain_why`,
`person::reviews::disabled_buttons_give_a_reason`, `person::council::a_council_can_be_cancelled_while_preparing`, and
`kernel::council::tests::debate::inactive_council_actions_are_rejected`.

To look at: `forge/request/view.rs` and `forge/pipelines/run.rs` already used `.grey(...)`, and `session.archive` in
the mission palette is History (valid on Main), so those were left alone. `Council::can_retry` derives the active
rebuttal round from `live` participant names (`rebut<n>-`) so remote mirrors match the host.

## Actions and shortcuts follow what is visible and focused

Reveal, Show diff, file/diff, hidden plugin tab, and terminal actions ignored visible focus. `files::shown_on_screen`
(`dock::doc_visible`, read-only `repos::shown`/`pages::shown_view`) gates `resolve_reveal` and `can_diff_shown`;
file, diff, and plugin views use `register_when`/`register_plugin_when` and raise in `View::set_visible`;
`keymap::continuations` and `shortcuts::toggle` use `actions::all_in(Some(window), cx)` and restore focus on close.
Rejected: `Workspace::shown()` alone. Watched by `person::files`, `person::plugins`, and `person::keys` guard tests.
To look at: `shortcuts::toggle` snapshots availability on open; `main.rs` menu bar still calls `actions::all(cx)`.

## Running pipelines lift only pipeline merge holds

Running pipelines enabled Merge and auto-merge despite conflicts or drafts. `held_with`/`block_reason` in
`crates/app/src/forge/merge.rs` lift only `Hold::PipelineRuns` and `Hold::PipelineFailed` while running, keeping other
holds greyed with their reason. Rejected: lifting no holds (breaks auto-merge). Watched by
`reviews::running_pipeline_does_not_clear_conflicts_or_draft_holds` and `running_pipeline_only_lifts_pipeline_holds`.
To look at: `Hold::Checking` stays blocked during a running pipeline until the forge finishes checking.

## Small ones

- Moved `jira.board.moveLeft` and `jira.board.moveRight` from `Group::Vcs` to `Group::Navigate` so they stay out of the
  VCS popup.
- Scoped `FixCard` navigation clicks (`Fix it yourself`, `See the re-check`) to the card's workspace scope.
- Greyed Prepare `Try again` offline and subscribed Worktrees and Tell fields to input changes so submit enables as
  soon as text is entered.
- Moved `Question` and `Choice` into `crates/core/src/backend/ask.rs` (re-exported from `backend.rs`) to stay under the
  800-line file cap.
- Suppressed `DragFile` and Reveal on historical refs (`Line::at_ref`, `path_items`); added `GotoLine` to `Loose`.
- `Activity::cancel_in` reports `Refused`/`Unknown` via `say` (`shell/jobs.rs` delegates); `sync_actions` deduplicates
  Fetch by repo family (`worktree_of`). Watched by `cancel_in_reports_refused_and_unknown_host_cancel` and
  `fetch_runs_once_per_repo_family_in_a_worktree_only_workspace`.
To look at: `today/repositories.rs` still lists main checkouts only.
