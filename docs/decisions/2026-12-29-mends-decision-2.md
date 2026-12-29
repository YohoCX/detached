# One place decides each rule

2026-12-29. Mends where two places made the same decision and came apart.

## The HTTP plugin tells what a request lacks and runs first
Send failed on transitive file or env variables and before-script reads, and prerequisites ran in file order.
`Form::lacks` and `Form::first` put missing names (minus what a prerequisite sets) and dependency-ordered lines
on each card; `missing_for` reads `card.lacks` with a piece-scan fallback when omitted, and `Fill::still_lacks`
trims satisfied fields after an environment change. Rejected: expansion in the app, or dropping the fallback.
Rule: `Form::lacks`, `Form::first`, `missing_for`. Test: `person: forms::what_a_value_needs_itself_is_asked_for_too`.
To look at: `Form::lacks` checks `Body::File`'s path, not placeholders inside that file; `Fill::still_lacks`
drops satisfied fields on an environment switch but does not add newly missing ones.

## Git HTTPS account choices come from the backend's host match
Repository Settings matched HTTPS accounts by case-sensitive substring, showed Automatic as pinned, and blamed
missing remotes when `accounts.json` failed to read. `accounts::repo_accounts` now sends `HostAccount.fits`
(optional on the wire, falling back to `parse_remote`), the picker reads `repo_accounts` directly, and errors
replace the empty note. Host and path rules belong in `accounts::fits`. Rejected: string checks in the view.
Rule: `accounts::repo_accounts`, `accounts::fits`. Tests: `person: settings::an_account_of_git_is_of_the_same_server`,
`core: accounts::tests::repo_accounts_groups_remotes_by_host`.
To look at: the merge-request picker still lists all accounts unfiltered (`forge::project::hosts` leaves
`fits: None`, `forge::project::account` skips `accounts::fits`), and `repo_accounts` is still keyed by repo
alone, overwriting other HTTPS hosts on the same repository.

## Search scope follows the repository picker
In a multi-repo mission, "Mission repos" searched one repo and "All repos" skipped outside workspace repos.
`search::source` now drives Go to File, Find in Files, recent files, placeholders, and row labels from
`RepoScope::mission_repos`; pressing Go to File again toggles a `narrow` flag instead of changing `scope`.
Matches `repo_menu`. Rejected: changing `RepoScope::repos` globally (single-repo views expect one repository).
Rule: `search::source`, `mission_repos`. Test: `person: search::the_picker_says_what_is_searched_in_a_mission`.
To look at: toggling Go to File twice from "All repos" (`Workspace`) resets `scope` to `All` (Mission repos).

## A fixed Changes view finds any checkout and keeps tabs per mission
A linked worktree's Changes tab and Compare showed nothing because Main's `session_checkouts` skips linked
worktrees; switching missions closed open diffs. `Changes::listed` now finds a fixed repo by `path_key` across
`Workspace::repos` and `session_repos`, and `Changes::change_tabs` keeps open, passing, and picked diffs per
mission. Rejected: putting all linked worktrees into Main's `session_checkouts` (mixes stray trees into Main).
Rule: `Changes::listed`, `Changes::change_tabs`. Test: `person: diffs::changes_show_a_worktree_and_keep_what_is_open`.
To look at: `dock::active_repo` and the footer branch pill still check `repos_at_hand` / `session_current`, so
global shortcuts and the footer do not yet follow a linked worktree's Repository page.

## Worktrees without commits of their own are not merged
A fresh worktree has HEAD in `main`, so it was called "merged and clean" and ticked for bulk removal.
`BranchesContaining` takes an optional `worktree` path; `api::branches_containing` returns empty while
`stray::has_work` sees no own commits. Repositories says "no commits of its own", skips it in counts and bulk
removal, and keeps manual removal. Reuses `stray::worked` on the same reply. Rejected: a new three-state RPC.
Rule: `stray::has_work`, `api::branches_containing`. Tests: `person: trees::only_worktrees_that_can_go_are_counted`,
`person: repos::worktrees_whose_work_is_merged_are_removed_together`.
To look at: older hosts ignore `worktree`, and `stray::has_work` relies on the reflog (`git log -g`).

## Trackers: linked plugins count, and issues carry their source
Non-tracker plugins left Home's "From an issue" spinning forever while dev trackers stayed hidden; unsourced
plugin issues sent transition ids, fetched Jira avatars, or sent empty targets without `toStatus`. `has_sources`
now counts `plugins::dev_dirs` (notifying `Settings::global`), and Home shows the button only when `trackers` is
non-empty or loading. `JiraRead::IssueDetail` fills optional `IssueDetail.source`; UI, board, and agents share
`TrackerSource::target_of` and `JiraTransition::leads_to` (falling back to `tr.name`). Rejected: async checks.
Rule: `kernel::jira::has_sources`, `TrackerSource::target_of`, `JiraTransition::leads_to`. Tests:
`person: issues::only_a_plugin_that_tracks_offers_an_issue_on_home`,
`person: issues::an_agent_moves_an_issue_whose_tracker_names_only_the_transition`.
To look at: `has_sources` still skips `manifest.tracker.is_some()`, so non-tracker plugins still wake
`JiraKeyCache` and `OwnCommits`; `IssueDetail.source` has no test of its own (and older hosts omit it).

## One mission owner for waiting items and active rounds
Remote Council and Fix asks and findings landed under Main, counts disagreed with Home, and clicking a live round
on Home opened the last visited mission. `kernel::waiting::missions` now resolves every entry (asks via owning
chat, `who.workset`, then `run_mission`; Councils and Fixes via `round_mission` then `path_key_in`) for local
views, counts, and remote `capture`. Home uses one `TurnTarget::Round` with `mission` via `chat::show_scoped`.
Rejected: separate local/remote attribution rules, or target variants without a mission.
Rule: `kernel::waiting::missions`, `owner::repo_session_in`, `TurnTarget::Round::open`. Tests:
`person: council::what_a_fix_asks_waits_under_its_mission`,
`person: council::a_council_at_work_opens_in_its_own_mission`.
To look at: `what_a_fix_asks_waits_under_its_mission` only failed on another machine before the mend.

## A workspace stays in one window
Returning from a dead remote host trapped the window when its prior local workspace was open elsewhere; Settings
Workspaces hid that status and said "Use". `Workspace::home` now skips workspaces held by another window and
picks the prior local one or the first free one; Settings asks `window::elsewhere` to say "In another window"
with "Go to window". Matches `Workspace::go_home` and the switcher. Rejected: two windows on one workspace.
Rule: `Workspace::home`, `settings::workspace::list`. Tests:
`kernel: workspace::tests::a_window_goes_home_to_a_workspace_that_no_other_window_has`,
`person: windows::settings_tell_a_workspace_of_another_window`.
To look at: when every local workspace is open in another window, `Workspace::home` still raises one.

## One tab strip at hand for Ctrl+Tab and stepping
`Ctrl+Tab` skipped file and terminal tabs, pulled off non-mission pages, and committed on any modifier change
without Ctrl held. `dock::tabs_at_hand` picks the active strip (terminal, file, or tool tabs on Mission; empty
off Mission or floating); Next, Previous, and Switch tab walk it, and release commits only if Ctrl was held.
Rejected: mixing every strip in one switcher, or making every palette close on its own opening chord.
Rule: `dock::tabs_at_hand`, `Palette::with_keys`. Test: `person: tabs::ctrl_tab_goes_along_the_strip_at_hand`.
To look at: palettes still do not close on their opening chord (except `Mode::Session`), and `Alt+Enter` still
attaches external docs instead of opening a row menu (`Shift+F10` / `Menu` does).

## Mission menu drags stay in one group and keys follow what is shown
Dragging missions across state groups or the held open row snapped back or inverted order; `Alt+Up`/`Alt+Down`
skipped the first mission from Home, bounced on loose chats, and did nothing under a hidden empty filter. Drag
payloads carry the effective `place` bucket and `can_drop` rejects others; `step` uses `plan.picked`, ignores
filters while hidden, and `current` reads `Workspace::shown` first. Rejected: dropping grouping or a hidden notice.
Rule: `missions::mission`, `missions::plan`, `missions::step`, `missions::current`. Tests:
`person: chats::a_mission_is_dragged_only_among_those_that_stand_alike`,
`person: chats::alt_and_an_arrow_go_through_missions_and_chats`.
To look at: when the menu is open and a filter matches zero rows, `Alt+Up`/`Alt+Down` still does nothing.

## Keymap owns local find and shortcut search
Rebinding or unbinding `find.here` was ignored in chats, files, and diffs; the shortcuts sheet failed on typed
names like `cmd+p` and ignored window availability. `kit::find` now binds no key to its own `Search` action so
`find.here` in `keymap.json` is the only one (the base field's search key passes on). Both Settings and the sheet
search via `keymap::Query`, and the sheet marks unavailable rows "Not here". Rejected: a flag or duplicate parser.
Rule: `kit::find::init`, `keymap::Query::matches_action`. Tests:
`person: keys::another_key_finds_in_a_chat_a_file_and_quick_look`,
`person: keys::the_sheet_of_keys_finds_them_by_their_names`.
To look at: `kit::find::init` still hardcodes Next/Previous, and standalone kit views have no key to open find.

## Plugin output uses one parser and one alert rule
Hooks dropped extra JSON fields and body-only notices that actions and schedules took, while warn/error notices
from schedules and actions missed OS alerts. All three now parse via `core::plugins::parse_output` and build
notices via `kernel::plugins::output::notice` (`Warn` -> `Wait`, `Error` -> `Fail`). Rejected: a strict hook parser.
Rule: `plugins::parse_output`, `plugins::output::notice`. Test:
`kernel: plugins::tests::a_plugin_that_warns_or_fails_is_told_by_the_system`.
To look at: extra or misspelled JSON keys in hook stdout are now ignored silently instead of logging an error.

## Settings search reaches repository tabs and keeps page hits
Searching Settings for "git" missed Updates, Search Everywhere hid setting hits when any page matched, and
stepping skipped matched repository tabs. `NavTarget::Tab` joins `visible_nav`, `"Git"` joins `nav::PAGES` for
Updates, and `Palette::everywhere` keeps unmatched `settings::holds` hits. Rejected: runtime label collection.
Rule: `Screen::visible_nav`, `nav::PAGES`, `Palette::everywhere`. Test:
`person: settings::a_search_reaches_every_setting_with_the_keys`.
To look at: `nav::PAGES` is still maintained by hand and can drift as settings change.

## Small ones
- Pipeline Run: `run_options` calls `forge::pipeline_project`, not `api::new_mr`, so unpushed/detached branches work.
- Log compare: `diff::list_changes` merges untracked and conflicted files for `(Rev, Worktree)` once for Log/Changes.
- Council dedup: `council::launch::start` compares against `Preview::finders` instead of unconfigured seats.
- Panel split preview: `dock::panes::splits` gates both the drag highlight in `skin.rs` and `drop_tab`.
- Repeated failures: `Activity::take_place` replaces equal failures in `notify_with_details`, matching `say`.
- Row tips and menus: mission, page, and task rows use `ListRow::tip` and `ListRow::right_click` directly.
- Motion switch: `kit::patterns::motion_toggle` draws the switch in both Settings and the background popover.
To look at: `dock::panes::splits` has no test of its own (a 120-line test was dropped).
