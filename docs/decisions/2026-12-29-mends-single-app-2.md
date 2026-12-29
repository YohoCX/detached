# Self-check answers, remote relay guards, private file tabs and key clashes

2026-12-29.

## Self-check answers stand above findings and in summaries

A Self-check Council over a question finished with "Nothing found in this round." on screen and finding counts
in the inbox summary, hiding the answer written in `done(note)`.

- `self-check` is handled as an outcome mode: the round page renders each `done(note)` from `state.cases()` above
  findings (and a waiting line until reported), and the inbox summary prints `answer:` lines instead of counts.
- Why: the built-in `self-check` mode instructs the reviewer to put its answer in `done(note)` with zero findings
  as a valid result, and the record already keeps participant notes.
- Rejected: adding `note`, `synthesis`, `outcome` and `ideas` to the `councils` GraphQL schema here, because
  changing the read schema is a wider contract decision.
- Rule: `outcome::has`, `outcome::render` (`crates/app/src/council/outcome.rs`) and `live::summary`
  (`crates/kernel/src/council/live/summary.rs`).
- Tests: `person::council::a_self_check_shows_its_answer` and
  `kernel::council::tests::modes::a_self_check_summary_gives_the_answer_instead_of_counts`.

To look at: agents querying `councils(run:)` over GraphQL still cannot read a participant's `note` directly, only
through the inbox summary; and `live::summary` returns after `answer:` lines for `self-check` without listing
finding counts if a self-check run also reports findings.

## Removing a remote machine's last or active relay asks first

Turning off `Public relays` on another machine's Network page saved at once and dropped its last relay, cutting it
off until someone sat down at it.

- Changing relays on another machine asks first whenever the new list is empty or drops the relay carrying a
  relayed connection. Turning off `Public relays` opens an inline `Keep` / `Turn off` banner like `Let other
  computers in`; removing an owned relay adds the warning to its existing confirmation dialog. Local changes and
  removals that leave another active relay save at once.
- Why: stops remote lockout without adding confirmation noise locally or prompting twice for an owned relay.
- Rejected: asking on every relay toggle, or showing a second banner after the owned-relay confirmation dialog.
- Rule: `Network::relay_cutoff` (`crates/app/src/remote/network.rs`).
- Tests: `person::machines::removing_the_last_relay_of_another_machine_asks_first` and
  `person::machines::the_network_page_of_a_machine_changes_that_machine`.

To look at: the guard lives only in the Network page UI, not in the kernel; and when another relay exists,
detecting removal of the active relay depends on `live_path` and `live_route` reporting `PathKind::Relayed`.

## Moving a private plugin file takes its open tab and draft with it

Sharing or making local an open private plugin file moved it on disk while the tab stayed on the deleted path, so
saving recreated the old copy (shadowing the shared file), and open private files never highlighted in the tree.

- `Tree::move_private` calls `panel::replace_file` (wired to `dock::file_tabs::replace_file`), which saves any
  unsaved draft under the new path's draft key, drops the old draft key, rebinds matching open tabs to the new
  `Doc` and updates `Workspace::shown`. `Tree::render` matches local private files against `Doc::Loose` and shared
  ones against `Doc::File` under `.detached/private/`.
- Why: routing through `panel::Opener` keeps `files/tree.rs` off `dock::` and gives future file renames one helper.
- Rejected: refusing the move while open or dirty (blocks normal work); keeping shared private files as
  `Doc::Loose` (loses repository file features).
- Rule: `file_tabs::replace_file` (`crates/app/src/dock/file_tabs.rs`), `Tree::move_private` and `Tree::render`
  (`crates/app/src/files/tree.rs`).
- Test: `person::forms::moving_an_open_private_file_keeps_its_tab_and_mark`.

To look at: moving a clean file open in Edit mode remounts the new view in Read mode (clean non-empty files open
in Read mode); and `replace_file` rebinds tabs in the current window only, not a second window on the same scope.

## The leader key alone is reserved, and clashes name every command

Recording the leader key alone on Keys offered `Use them here` while naming only the first command, then silently
unbound every leader sequence. Other multi-command prefix clashes also named only the first command.

- Recording the lone leader key is refused as reserved (like macOS menu keys), with no `Use them here` button.
  When a recorded chord clashes with several commands, `taken` is deduplicated and the error names every command
  that loses its keys while keeping the single-command wording unchanged.
- Why: `keymap.json` stores one override per command, so taking a prefix unbinds whole commands; refusing the lone
  leader stops accidental mass unbinding and listing every clashing command makes real prefix clashes plain.
- Rejected: changing `keymap.json` to subtract individual chords (breaks the one-override-per-action rule);
  refusing sequences that start with the leader key (blocks custom leader bindings).
- Rule: `Page::save` and `clashes` (`crates/app/src/keymap/page.rs`).
- Test: `person::keys::reserved_leader_and_multi_command_clashes_are_told_whole`.

To look at: binding a sequence that starts with the leader and hits an existing leader command still offers
`Use them here`, which unbinds both the direct chord and the leader chord of that command.

## Small ones

- `dock::place::widen` returns early when `room <= 0` or `part::least() / room >= 0.5` so keyboard resize never
  panics in tight windows or at 200% text, and `sizes::menu` clamps to `whole - part::least()`
  (`person::sizes::resizing_the_panel_by_keys_does_not_panic_in_a_small_window`).
- `appearance::reload` passes `active.path` as `last` to `files::find` only when `active.name == name`, so a broken
  active custom theme does not block switching to another theme
  (`person::looks::a_broken_theme_still_lets_one_switch_to_another`).
