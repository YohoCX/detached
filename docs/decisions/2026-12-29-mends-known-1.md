# Reading, failed and empty states stay apart

2026-12-29

## One rule for reading, failed, unconfigured and empty lists

In Merge requests, Pipelines and Checks, one empty or unhosted repo hid that others were reading, failed or lacked an
account; extra errors were dropped and Pipelines left failing repos unnamed.

- `Resource::known` and `Interest::known` (`kernel::resource`) return `Reading`, `Failed(why)` or `Is(value, err)`.
- `forge::bare` (`app::forge::bare`) decides empty states and banners: `Reading` while any reads, then `Failed` with
  every error by repo name, then `Setup` (account before `NoRemote`, dropping `NoRemote` once another read), then
  `Empty`. `MrList::collect_mrs`, `Pipelines::render_repos` (Refresh also reloads hosts) and `ChecksTool` (over
  `RepoFacts::runs_known`, waiting on `Workspace::loaded()`) call `bare()`; `today::reviews` reads `Known::error()`.

Rejected: separate empty checks per screen; showing empty once one repo is empty; letting `NoRemote` hide API errors.
Tests: `kernel::resource::tests::what_is_known_is_reading_failed_or_a_value`, `person::panel::checks_need_an_account`,
`forge::bare::tests::a_list_is_empty_only_when_every_repository_said_so`,
`person::requests::a_multi_repo_list_shows_every_error_and_setup_instead_of_empty`.
To look at: `ChecksTool`'s banner over rows offers only `Try again`, not `Open Accounts` on login errors.

## A failed refresh keeps loaded forge views on screen

A transient refresh error wiped an open merge request (diff, threads, reply box, merge widget) and cleared job rows.
`MrPage::body` and `render` (`app::forge::mr_page`) show a full-page error only when `self.mr` is `None`; with a
request loaded, the page stays, Commits and Changes resolve again, and a top banner shows the error with `Try again`.
`Pipelines::expanded` (`app::forge::pipelines::item`) draws a refresh error above the existing job rows.
Rejected: replacing loaded content on refresh failure, which loses active review state on short outages.
Tests: `person::reviews::a_failed_refresh_keeps_an_open_request_on_screen`,
`person::pipelines::jobs_stay_when_their_server_goes_down`.

## Unread or failed status and forge reads never say ready

Unread or failed git status counted as clean (`Ready to ship`); failed CI loads said `Ready to merge`; a later forge
outage was ignored; pushed work vanished from Home on outage; approved protected GitHub PRs still asked for review.

- `sessions::state::finished` needs a loaded clean status; `sessions::pipeline::of` gives `Pipe::Unread` without one.
- `RepoFacts::at` (`app::sessions::mission::facts`) maps a first failed read of runs or jobs to `Checks::Unknown`
  (`The checks could not be read`, with `Try again`), keeping older cached values; `Hold::Protected` asks for a review
  only when `approved == 0`.
- `RepoFacts::unread` checks refresh errors on `branch.mr` and failed `hosts`; `RepoFacts::mr` keeps a known open MR.
- `Pipe::Unknown` splits failed reads from `Pipe::Unread`. `pipeline::keep` never overwrites a read at the same commit
  with `Pipe::Unknown`; `finished()` allows it so pushed work stays on Home with its reason and no Merge button.

Rejected: dropping cached open MRs or checks on a refresh blip; hiding pushed work on outage; treating all
`Hold::Protected` as waiting for review.
Tests: `person::home::a_mission_with_an_unreadable_repository_is_not_ready`, `sessions::mission::next::tests`,
`person::panel::failed_checks_do_not_call_a_request_ready_to_merge`,
`person::requests::pushed_work_stays_on_home_when_the_forge_cannot_be_read`.
To look at: `finished()` accepting `Pipe::Unknown` yields `MissionState::Ready`, so Home and the sidebar show a green
ready mark beside `Merge requests could not be read` or `Ready for review`. Cached `Known::Is` checks can hold an old
`Ready to merge` during an outage. Under `Hold::Protected`, `approved == 0` cannot tell a second GitHub approval from
other rules, and has no test because the fake forge has no branch protection.

## Finish warns on unreadable files and known merge requests

Failed or slow git status and failed MR checks were skipped, letting Finish auto-finish or claim nothing was left.
`Stock::left` (`app::sessions::finish::left`) adds rows for failed git status (`its files could not be read`) and a
failed read of a known MR (`its merge request could not be read`, via `seen_mrs`), never unknown ones. `Sheet::asks`
(`app::sessions::finish::view`) says `Still looking at what is left…` until `Stock::ready`, leaving Finish clickable.
Rejected: warning on every failed `current_mr` read (every finish without an account would ask); blocking Finish.
Test: `person::finish::finish_tells_what_it_could_not_read`.
To look at: a status still `None` after the 3-second timer has no row in `Stock::left`, and a merge request opened
outside Detached is not warned about if its fetch fails.

## Forms and sheets say why they wait or refuse

Run… looked idle while reading options, `n`/palette stayed silent when busy, unconfigured repos showed an empty bar,
Create MR blamed failed previews on `Push this branch first`, Delete stayed `Still reading` after preview failure and
mislabeled non-agent blockers as agents, and Create/Run disabled without a reason.

- `Pipelines::open_run_for` (`app::forge::pipelines::run`) marks `Run…` busy for one cancellable `asking` task, falls
  back to `<repo> has no account or no remote to run pipelines with`, and shares `cant_run()` between `.grey(...)` and
  `n`/palette notices; `run_sheet` greys `Run` with its reason.
- `Form::way` (`app::forge::request`) returns `Way::No` on status errors and shows preview errors on unpushed branches
  while letting pushed ones go via the forge; `Form::lacks` greys `Create` with its reason.
- `Delete` (`app::sessions::delete`) uses `Ask::failed` for the tooltip and `Try again`, and shows the agent notice
  only when `blocker(..., Except::Nothing) != blocker(..., Except::Agents)`.

Rejected: opening an empty loading Run sheet (flickers when unconfigured or left); blocking pushed branches on preview
errors; adding an agent-only blocker helper to the kernel.
Tests: `person::pipelines::running_for_an_unconfigured_repository_says_why`,
`person::pipelines::run_pipeline_says_why_it_cannot_start`,
`person::pipelines::a_run_says_that_it_reads_and_why_it_cannot_start`,
`person::requests::a_new_request_form_says_what_holds_it_back`,
`person::past::delete_sheet_retries_failed_preview_and_names_only_agents`.
To look at: `open_run_for` still queries candidates sequentially; `kernel::forge::prepare::run_pipeline` and
`run_branch` still default to the local branch name when pushed under another (left open); `Delete::confirm` relies on
the disabled button rather than guarding `ask.busy || ask.plans.is_none()` itself.

## History and Usage separate errors from empty and bad dates

History showed the onboarding empty state on load errors, one provider error hid loading chats, and Usage's Refresh
reloaded the prior period while Custom dates were invalid. `Archive::missions` (`app::sessions::archive::missions`)
replaces the empty state with the error and `Try again` when a connected machine failed, keeping offline machines on a
dim line; `Archive::mission` (`reader`) keeps `Reading its chats…` beside provider errors. `UsageView::bar`
(`app::usage::view`) greys Refresh with `self.fault` on bad dates; pricing stays on the active workspace, matching its
`Prices` button.
Rejected: letting offline remotes replace the local empty state; reading pricing that `Prices` does not open.
Tests: `person::past::history_shows_errors_and_honest_cost_totals`,
`person::usage::custom_dates_hold_refresh_while_invalid`.
To look at: `Archive::mission` has no UI test because it needs synthetic resources under the app.

## Changes names its real base and keeps to shown repositories

Changes hardcoded `Against main`, showed empty while loading, leaked errors and Compare items for hidden repos, and
opened an empty Compare menu with no repositories. `Changed::against` (`app::sessions::changed`) reads the chosen or
mission base before diffs load; `Changes::head` (`app::sessions::changes`) falls back to the default branch, then
`the base`, filters trouble and Compare by `self.shown()`, hides empty Compare, and waits on `Workspace::loaded()`.
Rejected: running base diffs in `Uncommitted` or `Last turn` mode just for a label; hardcoding `main`.
Test: `person::diffs::changes_name_their_base_branch_and_keep_to_the_shown_repositories`.
To look at: `without_a_main_branch_one_says_what_to_compare_with` was updated to press `Against the base`.

## Mission overlaps show errors without hiding peer conflicts

When comparing overlaps failed, `Changed elsewhere too` vanished as if no other mission touched the same files.
`Mission::elsewhere` (`app::sessions::mission`) adds a dim `Could not be compared` row with its error and `Try again`;
`core` stays unchanged so one unreadable peer does not hide conflicts with readable peers.
Rejected: failing the whole overlap call when a single peer worktree cannot be read.
Test: `person::panel::a_mission_says_which_other_conflicts_with_it`.
To look at: `core::sessions::overlap::inspect_member` still treats an unreadable peer as unchanged, and
`core::sessions::candidates::candidates_for` still skips a repo whose worktrees fail to read; both need new defaulted
fields on the wire.

## Small ones

- `Totals::add` (`core::usage`, used by `merge_from` and `missions::totals`) adds unknown-cost and unpriced turns and
  models (`core::usage::tests::totals_add_up_with_what_has_no_price`,
  `person::past::history_shows_errors_and_honest_cost_totals`).
- `Sheet::preview` (`app::sessions::provision`) clears `self.error` on each check, and `provision::view::form` gates
  `Checking…` on `self.loading.is_some()`.
  Test: `person::missions::a_failed_check_in_add_repository_stops_checking_and_clears_when_mended`.

To look at: tests were not run on Linux or Windows because those machines could not be reached.
