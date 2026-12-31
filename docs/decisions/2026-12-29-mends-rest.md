# Finish notices, Home picks, and the Snow offer

2026-12-29

## Finish notifies instead of popping over active work

Clicking Finish on a mission and switching to another mission, page, or Settings let the Finish sheet pop up seconds
later over active work.

Decided: `Sheet` captures a `window::Since` when Finish starts. When something is left or loading fails and the person
is no longer in that place, the sheet closes and posts a notice (`<name> is not finished: something is left`, or
`<name> is not finished` with the error) whose `Open` action returns to the mission or workspace and opens Finish. The
patience timer only opens the loading sheet while the person is still there. A clean finish with nothing left still
completes silently.

Why: late background work must not steal focus or cover active work, while still giving a single click back to the
unfinished mission.

Rejected: cancelling Finish on navigation (leaves the person assuming the mission finished); showing the sheet over
another mission or Settings (steals focus and interrupts typing).

Rule: `Sheet::show` and `reopen_in` in `crates/app/src/sessions/finish.rs`.
Tests: `two_missions_finished_at_once_are_both_finished` and
`finish_while_away_notifies_when_something_is_left_and_finishes_when_clean` in `crates/app/tests/person/finish.rs`.

To look at: clicking `Open` on a Finish notice for a remote workspace that is still reconnecting waits on a Workspace
observer and cancels if the person moves to another workspace; verify multi-window focus when clicked from a second
window.

## The only repository stays unticked on Home

In a workspace with a single writable repository, unticking it on Home to start a mission without a worktree was
re-ticked by the next workspace notification or `Mod+N`.

Decided: auto-tick the sole repository only when the loaded set of writable repositories changes, or when a started
mission clears the form, and keep picks restored from `ui.json` alongside a draft.

Why: starting a mission without a worktree is a deliberate choice and must survive workspace refreshes and restarts.

Rejected: forbidding untick when only one repository exists (removes the ability to start without a worktree).

Rule: `Field::follow` in `crates/app/src/today/start.rs`.
Test: `the_only_repository_stays_unticked_when_unticked` in `crates/app/tests/person/home.rs`.

To look at: six single-repository person tests previously clicked the already-ticked repository chip before `Mod+N`,
relying on `follow` to tick it back; those redundant presses were removed in `home.rs`, `messages.rs`, `missions.rs`,
and `windows.rs`.

## Offer Snow once around New Year

The Background popover never showed the seasonal Snow offer described in `docs/LOOK.md`.

Decided: from 25 December through 7 January by the local clock (`kernel::clock::now` and `detached_core::os::local`),
the Background popover offers Snow once (`Try Snow` / `Not now`) unless Snow or Night snow is already active or
`ground.snow_offer` is set in `ui.json`. Answering the offer or picking another ground during the window stores
`ground.snow_offer = true`; toggling Motion or Behind the chat leaves the offer open. Nothing turns on by itself.

Why: matches `docs/LOOK.md` in the smallest way, persists across launches, and lets tests pin the date through
`kernel::clock::set`.

Rejected: turning Snow on automatically (goes against `docs/LOOK.md`); deleting the seasonal offer from `docs/LOOK.md`.

Rule: `offers_snow`, `answer_snow_offer`, and `set_ground` in `crates/kernel/src/ground.rs`, wired by `picker` in
`crates/app/src/shell/ground.rs` and `GroundPicker::offer` in `crates/kit/src/patterns/ground_picker.rs`.
Tests: `snow_is_offered_from_25_december_to_7_january_until_answered_or_changed` in `crates/kernel/src/ground.rs`,
`the_snow_offer_shows_and_answers_both_buttons` in `crates/kit/src/patterns/ground_picker.rs`, and
`snow_is_offered_once_around_new_year_without_turning_on_by_itself` in `crates/app/tests/person/looks.rs`.

To look at: `ground.snow_offer` is a boolean, so once answered the offer will not return in later winters; store the
season year instead if a yearly offer is desired.

## Small ones

- Prune completed `Task<()>` handles before pushing in Council's start form (`crates/app/src/council/live/form.rs`) and
  fix card (`crates/app/src/council/fix.rs`).
