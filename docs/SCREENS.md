# Every screen and its states

What a release is walked by: each screen is opened in each of its states, dark and light, on a narrow and a wide window.
A new screen gets its row with the change that brings it. Which shape a thing takes is settled in
[the decision](decisions/2026-12-25-shapes.md), how it looks in [the look](LOOK.md), what a person can do on them in
[the abilities](ABILITIES.md).

## The window, search, machines

| Screen | How one gets there | States | Shape |
| --- | --- | --- | --- |
| Window | start | menu, folded menu, 640, 900, 1680 px, dark, light | page |
| First start | no repositories; Settings, Updates | nothing added, some done, all done | page |
| Repositories over Home's field | Home | none chosen, some, many with `…`, a machine, a branch | line |
| Peek (Quick look) | a link from a chat, Home, a tool | one item, stacked, own page or none | peek |
| Way back in a peek | Back, Mod+[ | something behind, nothing behind | peek |
| Confirmation | whatever cannot be undone | with a note, with a command | confirm: a small sheet that begins on Cancel |
| Running a plugin's action | its button, Find Action | with a row, without | confirm |
| Notices | an event | one, three, more with `Dismiss all`, error, with an action | line |
| Jobs | pull, fetch | one, several | line in the menu |
| Search Everywhere | Shift twice | nothing typed, results, none | popover |
| Find Action | Mod+Shift+P | nothing typed, typed, none, not possible here | popover |
| VCS Operations | its key | nothing typed, typed | popover |
| Go to File, Recent files, Branches, Documentation | keys | some, none | popover |
| Switcher | Mod+K | missions, tabs, none | popover |
| Keyboard shortcuts | Help | list, typed | popover |
| Find in files | Mod+Shift+F | nothing typed, searching, found, none, wrong expression, at a revision, all repositories | popover |
| Tour | Help, first start | steps, last | card |
| Machines | Menu | none, one, offline, refused, other version, narrow, wide | page |
| Update of a machine | its row | new version, going, failed | row |
| Connect a machine | Machines, chooser of workspaces | choice, code, reaching, words, opening, connected, failed | sheet |
| Code of this computer | Let one connect | code, QR, expired, someone knocks | sheet |
| Someone connects | a knock | words, waits, done | sheet |
| Machine is away | a workspace on it | unreachable, access taken, off, unknown, other version, reading saved chats | page, band |
| Ports | More, Machines | own ones, other programs shown, forwarded, failed, machine away, filtered | page |
| Plugin's page | its tool | rows, none, row picked, details, reading, failed, off | panel |
| Plugin's terminal | its tool | runs, stopped | panel |
| Plugin's log | Settings, Plugins | some, none, failed | panel |

## Home and the menu

| Screen | How one gets there | States | Shape |
| --- | --- | --- | --- |
| Home | start, the menu, Mod+N | a day with nothing, work under way, no agent, no repositories, narrow | page |
| Field that starts a mission | Home | empty, written, repositories picked, its branch and what it goes from, a wrong one, an older machine, from an issue, starting, failed | card |
| Branch of the new mission | the branch over the field | one repository, several, a wrong name, a base that is not there, a branch that is there already | sheet |
| Needs you, work under way | Home | none, some, many, several machines | rows |
| Repositories on Home | Home | none, to commit, to push, to pull, several behind with `Pull all`, busy, the rest folded | rows |
| All repositories | `Changes`, `Terminal`, `New chat` on Home | with a chat, without | page, with a way back to Home |
| Menu | always | full, folded, over a narrow window | rail |
| More | the menu | closed, open, nothing behind it, a plugin's offer to stand in the menu | rows |
| Customize menu | More, a row's right click, palette | dragged, moved by keys, put away, taken out, reset | the menu itself |
| Missions in the menu | the menu | none, many, filtered, nothing found, needs you, working, ready, a chat without a mission | rows |
| Pages behind the avatar and the foot | the foot | background, settings, usage, another machine | menu, page |

## Files and requests

| Screen | How one gets there | States | Shape |
| --- | --- | --- | --- |
| Tree | a repository, the panel's tool | changed, ignored, private, filtered, empty, a branch or tag | beside the file |
| A file, reading | a click | code, Markdown, picture, large, binary, deleted, changed on disk | tab |
| A file, editing | Edit, Mod+Shift+E | clean, unsaved, draft of the last start, conflict with the disk | tab |
| A file its plugin colors | the same | colors, problems, marks to run, the plugin off | tab |
| A file its plugin gives as cards | the same | first look, filled, missing values, late, wrong text, narrow | tab |
| A variable | a chip, Mod+click in the text | value, secret, made by a run, missing | popover |
| Fill in values | Send with values missing | one, several, secret, failed to keep | popover |
| Variables, result | beside the cards | none, some missing, running, answer, failed tests, error, cancelled, history | pane, below when narrow |
| Environment | the file's head | none, one, several, one in another file | menu |

## Missions, their panel, History

| Screen | How one gets there | States | Shape |
| --- | --- | --- | --- |
| Mission's head | open a mission | short and long name, one and several repositories, narrow, panel shown and hidden, terminal running | line |
| Head's menu | `…` in the head | with a chat, without, one repository, missing worktree | menu |
| Panel's strip | the panel | 3 tools, 5 tools, documents, too many, dirty, passing, dragged | line |
| Overflow of tabs | `…` in the strip | hidden tabs with a cross | menu |
| `+` | the strip | one and two halves, repeated tools | menu |
| A tab's right click | a tab | tool, file, terminal, one tab | menu |
| Two halves | `Second tool under this one` | two, resized, one closed | panel |
| Closing with work running | cross, Mod+W | running, unsaved, both, several files | confirm |
| Tab of a tool this build lacks | saved panel | – | panel |
| Mission | first tab | empty, next step, working, ready, trouble, long names | panel |
| Next step card | Mission | ready to merge or why it cannot now, waits, checks run, blocked, with a button to fix, resolve or finish; none for a push or a new merge request, those are git's; while agents work only fix, resolve and a review | panel |
| Its menu | arrow of the button, `…` of a card without one | open each merge request, run failed checks again, look again | menu |
| What git can do | `…` of the changed files | open a merge request, push, check, write a message, ask to commit, show all; what cannot be done now is grey and stays in its place | menu |
| Tasks | Mission | none, next, later, waiting, paused, over the limit, all | panel |
| Changed files | Mission | up to five, by repository, folded; behind the target, none changed but behind, not known how far | panel |
| Changed elsewhere too | Mission | overlap, conflict with its lines, order | panel |
| Checks group | Mission | failed, runs, passed, folded | panel |
| Waits, Team, Services groups | Mission | none, some | panel |
| Councils | Mission, its plus starts one over the mission's branch | none, preparing, running, paused, ended with what it found, over the limit, no repository | panel |
| Trouble | Mission | missing worktree, no repository | line |
| Changes | tab, Mod+3 | nothing, loading, error, one and several repositories, only one, many files filtered, notes | panel |
| Changes with a file open | a file | narrow, wide, list hidden, seen, passing tab | panel |
| Compare with | `…` in Changes | one repository; several, chosen in a menu; a typed commit checked, found, not there | the list of branches to choose from |
| Checks | `+`, Mod+I | none, no server, runs, failed, passed | panel |
| Agents | `+`, Mod+5 | nobody, the lead with what it uses and the sum, not known on an older machine, works, asks, done, failed, stopped, Councils, a Council failed or incomplete, messages | panel |
| Open merge requests | the menu of the changed files | one, several, uncommitted, draft | sheet |
| Commit message | the menu of the changed files | reading, ready, stale | sheet |
| Add a repository | head's menu | none left, picked, customized, checking, refused, existing worktree | sheet |
| Adopt worktrees | `…` of All repositories and of Repositories, Settings › Workspaces, palette | none, some, taken by others | sheet |
| Remove worktrees | head's menu, History, "Review…" in Repositories, a repository's Worktrees | one, several with ticks, whose each is, clean, changed, locked, detached, at work, removed, failed, looking, none left, an older machine that cannot tell | sheet |
| Take out of the mission | head's menu | clean, changed, gone | sheet |
| Discard one worktree | `Remove…` beside one with changes | – | confirm over that sheet |
| Archive | head's menu, menu of missions | quiet (at once, with Undo), its agents stop first, other work goes on | notice, sheet |
| Bring back | History | worktrees there, missing | sheet only when they are missing |
| Worktree details, preparing | trouble, menu | runs, failed, ready, missing | sheet |
| Delete | head's menu, History, one or all by age | looking, clean, changed, unmerged branch, files not saved, its agents stop first, other work goes on, only worktrees can go, none left | sheet |
| Finish | the step, head's menu; every mission: History's `…`, palette | nothing left, something left, no missions, stopped, busy, note | sheet |
| Rename | head's menu, click on the name | – | field in place |
| History, missions | menu | none, one, many, long names, filters, nothing found, several machines, those away on one line with the date of the record, reading | page |
| History's menus | `…` | live, archived, deleted; all archived, by age | menu |
| Archived mission | a row | the note of its finish, one chat, several, none, other workspace, reading, error, deleted, its machine away | page, Back |
| Chats without a mission | History's `…` | none, some, closed tabs, clear | page, Back |
| Erase a line, clear chats | History's `…` | – | confirm |
| Usage | second tab | – | page |
| Terminal under the chat | Terminal | closed, one, several, split, expanded, running hidden | under the chat |

## The chat

| Screen | How one gets there | States | Shape |
| --- | --- | --- | --- |
| New chat | A mission without messages | Named, unnamed, past conversations, no Effort yet | Page |
| Preparing | A mission whose worktrees are made | Going, failed with Try again, queued messages | Lines in the talk |
| My message | Sent | Short, long with Show all, with files, hover tools | Bubble |
| Answer | The agent speaks | Text, headings, lists, table, wide table, quote, code, image, link, wide code | Text |
| Work, live | The agent works | Thinking, Writing, Running, Reading, starting | Line with a ring |
| Work, folded and open | After steps | Done, failed, outcome unknown, one thought, one file | Line that opens |
| Output of a step | Click on a step | Command, output, long output | Card in place |
| End of a turn | After an answer | Done, stopped, failed, changed model | Line on hover |
| Answer without its end | The model's limit of length or steps, a refusal | Go on, refused | Line under the answer |
| Changed files | After a turn | Closed, open, restore planned, restored, undo planned, failed | Line that opens, card for the restore and its undo |
| Docs out of date | After a turn | List, Update them | Lines |
| Ask: a command | Step by step, dangerous acts | One, several (1 of 3), long, many lines, danger, offline, answered | Card in the talk |
| Ask: a file | The same | Diff, folded diff, Show all | Card |
| Tell it what to do | Button of an ask | Writing | Field in the card |
| Questions | The agent asks | One, several with tabs, many answers, own words, answered, skipped | Card |
| Proposals | The agent proposes | Mission, worktrees, worker, plan, Council, issue, merge request, process | Card |
| Trust the settings of a repository | A repository with agent settings | Asked, What it means | Card over the box |
| Ask of another agent of the mission | A worker asks | One, several with Next | Card over the box |
| Ask over other apps, macOS | An agent asks while Detached is behind; Alerts turns it off | command, file, question, own words, several with Next, offline, light and dark | Small window in the corner |
| Queue | Enter while the agent works, here or on another machine | One, many, long, edited, dragged, removed with Undo, going now, off with a reason, back after a restart of the app | Rows over the box |
| Message to a machine | A chat on a host | Sending, refused, unknown, checking; nothing once it arrived | Words under the bubble |
| Stop | Stop, Escape, Cmd+. | Stopping, queue returned to the box, deaf agent (its process ends after 5 s, the talk stays) | Button, box |
| Failed turn | The provider's error | With Try again, tried again by itself | Red line |
| Crash | The agent exits | Restart, message kept | Red line, line over the box |
| Extra usage out | The provider's error |  | Line |
| Limit out | The plan's limit | Until when, goes on by itself or not, try now, go on with another | Banner over the box |
| Not installed, not logged in | A provider without its program | Install, Log in | Banner over the box |
| Newer version, restart | An update of the agent, Restart in `...` | Ready, starts later | Line over the box |
| App closed in the middle | Restart of the app | Go on | Line over the box |
| Council paused | A budget is out | Go on, offline | Banner |
| Message box | Always | Empty, written, long, busy, offline, in a terminal, files, long paste, image refused, back after a restart of the app, a file gone since | Box |
| Model | Box, Home | Few, many with Older models and a search, another agent from the next message on, one turned off, what is left of the limit | Menu |
| Effort | Box, Home | Levels | Menu beside the model |
| Context | Box | Not known yet, percent, yellow from 70, red from 85 | Ring; a click lists what takes the room |
| How it works | Box | Two ways, finer ways under a line | Menu |
| Slash commands, files, repositories, workers | `/`, `@` | List, not known yet, nothing found | List over the box |
| Search in the chat | Cmd+F, Head's `...` | Found, none | Bar over the talk |
| Latest | Scrolled up |  | Button over the talk |
| Chat's part of `...` | Head | Plugins, wake, restart, terminal; what is off says why | Menu |

## Repositories, log, branches, diffs

| Screen | How one gets there | States | Shape |
| --- | --- | --- | --- |
| Repositories | Menu | none, one, 14 in every state, long names, broken, no commits, offline, reading, filtered, "Needs a hand", 900 and 1680 px, dark | page |
| Folder of repositories | its row, `…` | added by the owner, found | section, menu |
| Repository's menu | `…`, right click | own, read only, on a host | menu |
| Branches in that menu | "Branches" |  | submenu |
| Removed | the list's last group | folded, open | section |
| Add repositories, a folder | `Add` | empty, looking, found, many filtered with ticks out of sight, none, wrong path, on a host | sheet |
| Add repositories, a link | "A link" | empty, cloning, failed | sheet |
| A repository | its row | files, 900 px, long name, broken, no branch, unknown | page |
| A repository that cannot be read | its row | no repository any more, on a host | the page |
| Files of a repository | tab | none yet, reading, one, error | tab |
| Tree's branch or tag | "Working tree" | reading, chosen, typed | the list of branches to choose from |
| Tree's `…`, menus of a file, folder, repository | `…`, right click |  | menu |
| New private file | "New…" in the tree | empty, wrong name, busy | took the tree's place |
| Changes of a repository | tab |  | tab |
| Log of a repository | tab | full, loading, none, no match, error, narrow (details below) | tab |
| A commit's details | a row | one, two, range, compared with local, error | beside the list |
| A commit's menu | right click, Shift+F10 | one picked, two picked | menu |
| New branch from a commit | that menu |  | a bar in the log |
| File history, line history | menu of a file, palette |  | log |
| Branches of a repository | tab | many, none, typed, error, read only | tab |
| Branches | Mod+B, the button with the branch | reading, recent, typed, none, delete | list over the page |
| Branches to choose from | wherever a branch is asked for: the tree, Changes, pipelines and a run, a Council, a repository added to a mission, what a new mission goes from, the branch to track | reading, failed, chosen now, typed, "Use “…”" for a tag or a commit | list over the page or the sheet that asks |
| What to do with a branch | `›` | local, remote, current, a mission's work that can go into its target or why not | the same list, one level in |
| New branch | `New branch`, the list | empty, busy, taken | sheet |
| Not merged, delete on the server | Delete |  | confirm |
| Fetch, Pull at the panel's foot | the foot | running, counting | icon buttons |
| Results of fetch, pull, prune, checkout | notices | done, failed, some failed | notice |
| Settings of a repository | tab | own accounts, none, read only | tab |
| Docs | More, tab, panel's tool | reading, none, no index, stale, unreadable, typed, on a host | page, tab, tool |
| Create index | that button |  | sheet |
| Diff | a file of a commit, Show diff | split, unified, new, deleted, renamed, binary, picture, large, submodule, conflict, unchanged, reading, error | panel's tab, log |
| Go to line | Ctrl+G | empty, wrong | field over the text |
| Save a report from a host | link in a chat | choosing, bytes, saved, failed | sheet |
| Workspaces and machines | the workspace's name, Mod+O | one, many, offline, typed, open in another window | list over the page |
| Another window | Shift+Mod+N, Open in a new window in that list | beside the first, back after a restart, every workspace has its window | window |
| Rename, delete, new workspace | that list | busy, taken name | sheet, confirm |

## Merge requests, pipelines, issues

| Screen | How one gets there | States | Shape |
| --- | --- | --- | --- |
| Merge requests | Menu, the panel's + | list, filter, search, one repository, all of them in groups, many | page, panel |
| Merge requests, nothing to list | The same | loading, none, nothing found, error with Try again | sentence |
| Merge requests, not connected | The same | no account, several accounts, another host, no remote | sentence with one button |
| A merge request | List, chip of the branch, a link in a chat, a card of the board | loading, error, closed, merged, draft, narrow | page, tab of the panel, peek |
| Overview | A merge request | description, none, ready, cannot be merged, waits for the pipeline, pipeline failed | page |
| Close, reopen, draft, approve, request changes | Bar of the overview, its menu | busy, failed | buttons, menu |
| Threads | Overview, under a line of the diff | open, resolved, outdated, reply, kept draft | rows |
| Review not sent yet | Comments added to a review | written, sent, discarded | bar |
| Suggestions | A `suggestion` block in a thread | plain | code |
| Commits | Tab | one, many, none, history is fetched, not reachable | list with the commit beside |
| Changes | Tab | files, many filtered, renamed, binary, none, the request moved | list with the diff beside |
| Pipelines of a request | Tab | none, one, several, running | list |
| Merge | Merge… | method, delete the branch, wait for the pipeline, busy, failed | sheet |
| Conflicts | A request that cannot be merged | status in the bar, button off | line |
| Chip of the branch's request | Foot of the panel | none, offer to create, open, several | tag |
| Create merge requests | Chip, list, key | one repository, several with ticks, target by a list of branches, from a fork, issue to move, not committed, busy, failed in one of them, not pushed, an older machine keeps its target | sheet |
| Pipelines | Menu, Checks | list, by branch, by status, one and several repositories, none, error | page, panel |
| A pipeline | Its row | running, passed, failed, manual, retry, cancel | row that opens |
| A job and its log | Its row | running, long, cut to the last 1 MB, steps only, empty, failed, only what failed, connection lost | peek, tab beside the chat |
| Run pipeline | Run…, key | branch, variables, workflow and its inputs, failed | sheet |
| Issues, list | Menu, the panel's + | list, pages, search, none found, loading, error | page, panel |
| Issues, not connected, wrong token | The same | no account, a refused token | sentence with a button |
| Issues, board | Board | columns, limits, filters, sprint, dragging, refused move | page |
| Which way to move | A move with several ways | list | menu in the middle |
| An issue | List, board, chip of the branch, a merge request's tag | text, comments, people, none of them, loading, error | beside the list, peek |
| Transitions that ask for fields | A move refused by Jira | error with its text | notice |
| Chip of the branch's issue | Head of the mission, rows of requests and branches | loading, status, unavailable | tag with a menu |
| Limits and people of the board | Board | `1 / 2`, a card without a person | words |

## Council, terminal, processes, usage

| Screen | How one gets there | States | Shape |
| --- | --- | --- | --- |
| Council, list of tasks | `+` of the panel, search, a mission's Checks | none, loading, by day, broken archive, stale after a failed refresh, read-only repository, 1 and many repositories | panel |
| Council, start | `Start` of the list; the plus of a mission's Councils; an MR, a plan file | branch, MR, issue, document, question; who takes part as usual, chosen for all, chosen for one, a choice that cannot be, an older host; checking, agents may work, may not, settings to accept, error, busy, budget wrong | in the panel's place from the list, a sheet from elsewhere |
| Council, a round: head | a task, a chat's line, a finding | running, paused, preparing, done, ship, do not ship, incomplete, cancelled, failed, interrupted, offline host | tab of the panel |
| Council, participants | in the round | queued, running, quiet, retrying, done, failed | section |
| Council, findings | in the round | none, clean, filtered to none, set aside, many, long titles, narrow | list |
| Council, one finding | a row | verified, unverified, fixed, dismissed, deferred, without a file, file unchanged, conflict | beside or under the row |
| Council, dismissal | `Dismiss` | words asked | line in place |
| Council, a fix | `Fix it` | reading, settings to accept, agents may not work, brief, making, working, re-check, passed, failed, merged, thrown away, on a remote branch | card in the finding |
| Council, take or throw away a finder's branch | in the round | local, for you to push, dirty | line, confirm |
| Council, flow | `Flow` | full, archive without first findings, narrow | tab in the round |
| Council, timeline | `Timeline` | full, running, no times, event times shown | tab in the round |
| Council, outcomes | a question, a document, triage | waits, ended without, six answers, sides, ideas, edits | in the round |
| Council, a task's rounds | `…`, a row of the list | loop on, stopped, due, running, folded, fixes between | tab |
| Council, statistics | the list, `…` | none, loading, old, failed, rows, unfolded, debates | in Usage |
| Terminal, below the mission | `Terminal`, Mod+T | one, several, dragged, split, whole height, hidden with a command, long title, long path | strip (shell) |
| Terminal, the screen | a tab of it | shell, full-screen program, viewing a host's, paused link, scrolled, composing | strip |
| Terminal, find | Mod+F | empty, none, found, picked | bar over the corner |
| Terminal, links | Mod+click | address, path, wrapped, a localhost of a host (through a forward) | plate under the pointer |
| Terminal, cannot start | a restored tab, no folder | the reason, a shell of another machine that ended | sentence, `New terminal` |
| Terminal, on a host | a remote mission | connected, slow, lost, controlled from elsewhere | line over the screen |
| Terminal, where to open it | the strip's `+` | the folder of all the repositories, each of them, a host's and this machine's, offline | menu |
| Terminal, folder missing | Mod+Shift+T |  | notice |
| Processes, list | Mod+6, `+`, a repository's tab | no repository, none, loading, failed to load, defined, running, ready, port, ended, failed, definition gone, waits for a yes, agents may not work | page, peek, panel, tab |
| Processes, one open | a row | as above; a check | under its row |
| Processes, add and edit | `New process`, `Edit` | new, name taken, invalid, saving, failed | in place |
| Processes, delete | the open one, right click | stopped, running | confirm |
| Processes, no check | under the list | no scripts, scripts, preview, scripts unreadable | card |
| Processes, log | the open one | none, short, over 500 lines, host's loading, host's failed | block |
| Usage | foot of the menu, More, a key | nothing yet, a day, many days, custom dates, wrong dates, counting, failed, a machine away or old, prices missing | page, peek |
| Usage, table | its tabs | agents, models, repositories, missions, work, chats; sorted | table |
| Usage, part of the limits | under the chart | none, one, several periods | lines |

## Settings

| Screen | How one gets there | States | Shape |
| --- | --- | --- | --- |
| The frame: groups, menu, search, Back | Mod+, , the menu's foot | wide, narrow (900, 420), search with hits, nothing found, exception found by a repository's name, a mark on a page that waits | page over the window |
| The frame: search | the same | words typed, Escape | menu |
| Appearance | General | theme, mode, text size, background, own picture, motion | page |
| Alerts | General | three answers, Answer over other apps on macOS | page |
| Keys | General | list, search, nothing found, recording, conflict, reserved keys, failed save, own keys with Reset, terminal or shell | page, recorder in the row |
| Updates | General | the git it runs or that it does not; off, idle, checking, up to date, offered, downloading, verifying, ready, failed, deb, a service; what a restart ends | page, banner |
| Log | Updates, Open the log | empty, rows, one unfolded | sheet |
| Hidden files | Repositories | empty, rows, bad pattern, busy, another machine | page |
| Installed agents | Agents | on, off, looking, missing, old, blocked, log in, terminal in the row, download, update, rollback, own path, another machine, offline | page, details unfold |
| New missions | Agents | no agent, one, several, no models yet, Councils off, another machine, offline | page |
| Asks you first | Agents | defaults, let through, always allowed, another machine, offline, older | page |
| Limits and prices | Agents | no limit, up to, none; prices empty, built in, own, being typed, wrong; another machine, offline, older | page |
| Accounts | Connections | empty, checking, signed in, dead token, offline, form new and edit per service, fault, busy | page, the form a sheet, removing a confirm |
| Network | Connections | off, on, others connected, asks before off, own relays, adding one, check, another machine, offline | page |
| Environments | Connections; Repositories; a repository's page | empty, list, many variables, new, edit, unsaved while switching, behind another repository, from farther levels | page or part of one, removing a confirm |
| Repositories, defaults | Repositories | check unset, being typed, from a file; agents may work with forks and remote, or not; skills and environments unfolded | page |
| Repositories, exceptions | the same | none, folded, unfolded, by folder; menu to add | rows, menu |
| Workspaces | Repositories | one, several, new, rename, delete, no repositories, taken off the list | page |
| A repository's settings | its page, tab Settings | default, own values, read only | tab of a page |
| Skills | Repositories, unfolded | loading, failed, empty, off, not trusted | part |
| Sharing, Worktrees | a repository's page, its tabs; Sharing also over a mission, from what waits for a yes | recipe trusted or not, none, some, failed | tab of a page, page over a mission |
| Plugins, installed | Plugins | loading, empty, on, off, waits, broken, update out, details, secrets, tools, own settings, only this workspace | page |
| Plugins, catalog | Plugins | loading, unreachable, none fits, installed, update out, other machine | page |
| Plugin from Git | catalog | empty, fault, busy | sheet |
| What a plugin runs | after adding, Look | runs code, only skills, busy, failed | sheet |
| Remove a plugin, turn off one with a live screen | details, switch | asking, busy | confirm |
| Palette, chooser | a key, over Settings | open | overlay |
