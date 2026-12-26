# Default keymap

**Mod** is Cmd on macOS and Ctrl on Linux and Windows. On Linux, `Super` names the Super key (`Meta` is also accepted in `keymap.json`).

- **Mod+letter does the usual thing:** N new, T terminal, W close, S save, F find, D diff, B branches, J what waits for you, E recent files, L line, `,` settings, `.` stop.
- **The pickers:** Mod+P files, Mod+Shift+P commands, Mod+K missions and tabs, Mod+O workspaces, Ctrl+Tab recent, Shift Shift everything.
- **Mod+digit opens a part of the window:** 1 files, 2 menu, 3 changes, 5 agents, 6 processes, 9 log.
- **Mod+Shift+Space is the leader.** A letter for every page and tool follows it, and which-key lists them.
- **Arrows:** Alt+↑/↓ switch missions; the parts of the page and tabs move with the platform's own keys.
- **In a terminal on Linux and Windows, add Shift** (as you do for copy and paste).

Record chords in Settings › Keys. To edit by action id, open `keymap.json` in the config directory
(`~/Library/Application Support/com.w-devs.detached`, `~/.config/com.w-devs.detached` or
`DETACHED_CONFIG_DIR`) and choose Reload in Keymap to apply changes. For example,
`{"file.goto": "Cmd+Shift+N"}` changes Go to file. An empty or invalid override unbinds the action;
an unknown id is ignored. An override to a key without Cmd, Ctrl or Alt (other than function keys)
applies only from navigation. The Owner column names the vertical that owns an action
([verticals](decisions/2026-12-07-vertical-contracts.md)). On macOS the menu keeps Cmd+Q, Cmd+H,
Alt+Cmd+H and Cmd+M; they cannot be overridden.

**Windows:** uses the Linux column without its Ctrl+Alt rows (`panel.rightRail` is unbound on
Windows, where Ctrl+Alt is AltGr). **Layouts:** non-Latin layouts (such as Russian ЙЦУКЕН) match by
physical key; French AZERTY and Czech add Shift to digits (`Mod+Shift+1…9`).

Plugin tabs use `plugin.<id>.<tab>`. A tab's commands use `plugin.<id>.<tab>.<action>` while the
tab is active. Bind either form in `keymap.json` and reload. Installed plugins supply no default
chords.

Press Cmd+Shift+Space (Ctrl+Shift+Space on Linux and Windows) to see the which-key hint. Follow it with:
- Go to: O Home, S Switch mission, H Workspaces, R Repositories, Y Machines, A History, Space Find action.
- Mission: N New mission, C Changes, I Checks, K Agents, X Processes, B Branches, P Ports, Down for a second
  tool, Z for the panel over the whole window.
- Tools: T Terminal, M Merge requests, G Pipelines, L Issues, D Docs, Q Usage.
- Window: W new window, F navigation labels, ? Keyboard shortcuts.

Esc dismisses the hint.
An override can be a sequence of chords separated by spaces, such as `"panel.repositories": "Ctrl+G R"`.
Each override replaces all default chords for its action; one of an action that is gone moves to
what took its place. The leader works everywhere, terminals and text fields included; a custom
sequence starting with Cmd (Ctrl on Linux) works in text fields and in terminals when its first
stroke passes the terminal rule, while one starting with a plain key works only from navigation.

Press **`f`** from navigation to label visible, enabled controls with two letters. The first letter
narrows the labels and the second activates the matching control. Esc, any other key, a mouse press,
scrolling or a focus change dismisses the labels.

| Action id | Action | Keys | Milestone | Owner |
| --- | --- | --- | --- | --- |
| `search.everywhere` | Search everywhere in the session | Double Shift | M1 | V3 |
| `file.goto` | Go to file in the session | Cmd+P | M1 | V3 |
| `find.inFiles` | Find in session files | Cmd+Shift+F | M1 | V3 |
| `action.find` | Find action | Cmd+Shift+P, Cmd+Shift+Space Space | M1 | V3 |
| `file.recent` | Recent files | Cmd+E | M1 | V3 |
| `editor.gotoLine` | Go to line | Cmd+L | M1 | V2 |
| `file.edit` | Edit the open file; Escape goes back to reading when nothing is left to save | Cmd+Shift+E | 0.11.2 | F |
| `file.save` | Save the open file | Cmd+S | 0.7.2 | F |
| `file.run` | Run the plugin mark at or above the caret, or the card at hand in Read; ↑ ↓ walk the cards | Cmd+Enter | 0.11.1 | F |
| `file.reveal` | Reveal focused file or chat row in Finder / Show in Folder | Cmd+Shift+R | 0.9.0 | F |
| `nav.back` / `nav.forward` | Back / forward | Cmd+[ / Cmd+] (Alt+Left / Alt+Right on Linux) | M1 | F |
| `panel.project` | The files of the mission, in its panel | Cmd+1 | M1 | F |
| `panel.repositories` | The Repositories page | Cmd+Shift+Space R | 0.7.1 | V1 |
| `panel.machines` | The Machines page | Cmd+Shift+Space Y | 0.11.0 | F |
| `mission.new` | Home, its field ready for a new mission | Cmd+N, Cmd+Shift+Space N | 0.8.0 | M1 |
| `session.adopt` | Adopt worktrees… | — | Sessions | F |
| `session.addRepo` | Add a repository to the mission | — | Sessions | F |
| `session.archiveCurrent` | Archive the mission | — | Sessions | F |
| `session.rename` | Rename the mission in its head | — | Sessions | F |
| `work.finish` | Finish the mission: what is left first | — | Sessions | F |
| `work.finishAll` | Finish every mission of the workspace | — | Sessions | F |
| `session.archive` | The History page | Cmd+Shift+Space A | Sessions | F |
| `panel.log` | Log for the focused repository | Cmd+9 | M2 | F |
| `panel.docs` | Docs (over a mission, or page) | Cmd+Shift+Space D | H7 | H7 |
| `vcs.update` | Update project (pull) | — | M1 | V1 |
| `vcs.fetch` | Fetch the current repo | — | M1 | V1 |
| `vcs.fetchAll` / `vcs.pullAll` | Fetch / pull all repos | — | M1 | V1 |
| `vcs.checkout` | Checkout branch… | Cmd+B, Cmd+Shift+Space B | M1 | V1 |
| `vcs.newBranch` / `vcs.deleteBranch` | New / delete branch | — | M1 | V1 |
| `vcs.prune` / `vcs.pruneAll` | Prune remote branches (focused / all session repos) | — | M1 | V1 |
| `vcs.popup` | Git operations popup | Cmd+Shift+G | M1 | V3 |
| `diff.show` | Show diff | Cmd+D | M1 | V2 |
| `diff.next` / `diff.prev` | Next / previous change | F7 / Shift+F7, N / P in a diff | M1 | V2 |
| `app.settings` | Settings (accounts, removed repos, git) | Cmd+, | M1 | V1 |
| `app.quit` | Quit | Ctrl+Q on Linux and Windows (Cmd+Q menu on macOS) | 0.9.0 | F |
| `panel.mergeRequests` | Merge requests (over a mission, or page); ↑ ↓ / j k pick, Enter opens, R refreshes, C creates | Cmd+Shift+Space M | M2 | V5 |
| `panel.pipelines` | Pipelines (over a mission, or page); ↑ ↓ / j k pick a run or job, Enter opens, R refreshes, N runs | Cmd+Shift+Space G | M2 | F |
| `vcs.fileHistory` | History of the open file | — | M2 | V4 |
| `vcs.lineHistory` | History of selected lines in the file editor | — | | V4 |
| `mr.create` | Create a merge request from the current branch | — | M2 | V5 |
| `pipeline.run` | Run a pipeline for a branch | — | M2 | V5 |
| `markdown.preview` | Toggle the preview of an open markdown file | — | M2 | V2 |
| `panel.terminal` | Show or hide the terminal strip under the chat; on its host in a host workspace. On Linux and Windows a focused terminal keeps Ctrl+T, and the leader's T hides the strip | Cmd+T, Cmd+Shift+Space T | M2 | V7, RM35 |
| `panel.terminalLocal` | A terminal on this machine, in the terminal strip | Cmd+Shift+T | 0.8.0 | RM35 |
| `agent.chat` | New chat in All repositories; a mission has one | — | M2 | H11 |
| `agent.chatInRepo` | A new mission, the repository in view picked | — | 0.9.3 | H11 |
| `chat.stop` | Stop the running agent in the active chat | Cmd+. | 0.9.0 | H11 |
| `tabs.next` / `tabs.prev` | Next / previous tab in the focused pane | Cmd+Shift+] / Cmd+Shift+[ (Ctrl+PgDn / Ctrl+PgUp on Linux) | W4 | F |
| `panel.sessions` | Show or hide the menu | Cmd+2 | Sessions | F |
| `menu.customize` | Customize the menu | — | 0.11.2 | F |
| `panel.changes` | Changes screen | Cmd+3, Cmd+Shift+Space C | Sessions | F |
| `room.ci` | Checks | Cmd+I, Cmd+Shift+Space I | Sessions | F |
| `room.processes` | Processes (over a mission, or page) | Cmd+6, Cmd+Shift+Space X | Sessions | F |
| `chat.workers` | Agents of the mission | Cmd+5, Cmd+Shift+Space K | Sessions | F |
| `panel.council` | Councils: start one, and the earlier ones | — | 0.11.3 | F |
| `text.increase` | Increase text size | Cmd+= / Cmd+Shift+= / Cmd++ | 0.8.0 | F1 |
| `text.decrease` | Decrease text size | Cmd+- | 0.8.0 | F1 |
| `text.reset` | Reset text size | Cmd+0 | 0.8.0 | F1 |
| `panel.rightRail` | Show or hide the panel | Cmd+Alt+B (unbound on Windows) | 0.8.0 | F |
| `session.chatOnly` | Hide the menu and the panel, and bring them back | Cmd+Shift+M | 0.8.0 | F |
| `session.switch` | Switch mission or tab | Cmd+K, Cmd+Shift+Space S | Sessions | F |
| `hints.open` | Show navigation labels | F, Cmd+Shift+Space F | 0.8.0 | X4 |
| `keymap.sheet` | Keyboard shortcuts sheet | Cmd+/, ?, Cmd+Shift+Space ? | 0.9.0 | F |
| `waiting.show` | The next thing that waits for one, wherever it is; Home when nothing does | Cmd+J, Cmd+Shift+Space O | 0.8.0 | F |
| `session.next` | Next mission | Alt+Down | Sessions | F |
| `session.prev` | Previous mission | Alt+Up | Sessions | F |
| `pane.splitDown` | A second tool under the first | Cmd+\ (unbound on Linux), Cmd+Shift+Space Down | Sessions | F |
| `pane.next` | The next of the chat, the terminal strip, the panel and its lower half | Alt+Tab / F6 on Linux | Sessions | F |
| `pane.prev` | The previous of them | Alt+Shift+Tab / Shift+F6 on Linux | Sessions | F |
| `pane.maximize` | The panel over the whole window, and back | Cmd+Shift+Enter, Cmd+Shift+Space Z | Sessions | F |
| `pane.close` | Close the panel's lower half, then the panel | Cmd+Shift+W | Sessions | F |
| `tab.close` | Close the tab in focus, never the window | Cmd+W | Sessions | F |
| `tabs.switcher` | Switch tab | Ctrl+Tab | Sessions | F |
| `tabs.switcherBack` | Switch tab backward | Ctrl+Shift+Tab | Sessions | F |
| `pane.focusLeft` | Focus the chat | Cmd+Alt+Left / Ctrl+Shift+Left on Linux | Sessions | F |
| `pane.resizeLeft` | Wider panel | Ctrl+Cmd+Left / Alt+Shift+Left on Linux | Sessions | F |
| `tab.moveLeft` | Move tab left | Cmd+Alt+Shift+Left / Ctrl+Shift+PgUp on Linux | Sessions | F |
| `pane.focusRight` | Focus the panel | Cmd+Alt+Right / Ctrl+Shift+Right on Linux | Sessions | F |
| `pane.resizeRight` | Narrower panel | Ctrl+Cmd+Right / Alt+Shift+Right on Linux | Sessions | F |
| `tab.moveRight` | Move tab right | Cmd+Alt+Shift+Right / Ctrl+Shift+PgDn on Linux | Sessions | F |
| `pane.focusUp` | Focus the panel's upper half | Cmd+Alt+Up / Ctrl+Shift+Up on Linux | Sessions | F |
| `pane.resizeUp` | Higher lower half | Ctrl+Cmd+Up / Alt+Shift+Up on Linux | Sessions | F |
| `pane.focusDown` | Focus the panel's lower half | Cmd+Alt+Down / Ctrl+Shift+Down on Linux | Sessions | F |
| `pane.resizeDown` | Shorter lower half | Ctrl+Cmd+Down / Alt+Shift+Down on Linux | Sessions | F |
| `window.new` | New window, on a workspace that no window has | Cmd+Shift+N, Cmd+Shift+Space W | 0.11.3 | F |
| `workspace.switch` | Workspaces of every machine, what is in them | Cmd+O, Cmd+Shift+Space H | 0.8.0 | RM31 |
| `remote.connect` | Connect to a host… | — | 0.8.0 | RM31 |
| `ports.open` | Ports (over a mission, or page) | Cmd+Shift+Space P | 0.9.0 | RM31 |
| `tour.welcome` | Show welcome tour | — | 0.9.3 | tour |
| `tour.whatsNew` | What is new: the release notes of this version | — | 0.9.3 | tour |
| `panel.jira` | Issues (over a mission, or page) | Cmd+Shift+Space L | 0.9.3 | Jira |
| `jira.board.up` / `jira.board.down` | Previous / next card on Jira board | Up / Down | 0.9.4 | Jira |
| `jira.board.left` / `jira.board.right` | Previous / next column on Jira board | Left / Right | 0.9.4 | Jira |
| `jira.board.open` | Open selected Jira card detail pane | Enter | 0.9.4 | Jira |
| `jira.board.moveLeft` / `jira.board.moveRight` | Move selected Jira card left / right one column | Shift+Left / Shift+Right | 0.9.4 | Jira |
| `settings.project` | Settings of the repository | — | 0.9.4 | Settings |
| `panel.usage` | Usage (over a mission, or page) | Cmd+Shift+Space Q | 0.9.4 | Usage |
| `extDoc.attach` | Attach external document to chat | — | 0.9.4 | plugins |
| `terminal.selectAll` | Select all in the focused terminal | — | 0.10.0 | V7 |
| `terminal.fontIncrease` | Increase font size in the focused terminal | — | 0.10.0 | V7 |
| `terminal.fontDecrease` | Decrease font size in the focused terminal | — | 0.10.0 | V7 |
| `terminal.fontReset` | Reset font size in the focused terminal | — | 0.10.0 | V7 |
| `terminal.find` | Find in the focused terminal | Cmd+F | 0.10.0 | V7 |
| `terminal.findNext` | Find next (older) match in the focused terminal | Cmd+G | 0.10.0 | V7 |
| `terminal.findPrev` | Find previous (newer) match in the focused terminal | Cmd+Shift+G | 0.10.0 | V7 |
| `terminal.rename` | Rename the active terminal tab | — | 0.10.0 | V7 |
| `find.here` | Find in the chat, file or diff with the keyboard, else in the one in sight | Cmd+F | 0.11.3 | Files |

Chords are bound in the window's context, so a focused text field or editor keeps its own binding of
a chord: Cmd+[ and Cmd+] (outdent, indent) in an editable multi-line field, and on macOS Cmd+Shift+F
(replace) in an editor. A file in Read is the exception: there the app's chords win,
while Cmd+C stays its own. The `jira.board.*` keys work only on the Jira board, and
N / P for `diff.next` / `diff.prev` work only in a diff, outside text fields.

On macOS, a focused terminal passes every app-bound Cmd chord (except Cmd+C and Cmd+V; unbound Cmd+A
selects all), Ctrl+Tab, Alt+Tab/Alt+Shift+Tab, Double Shift and the leader to the app. On Linux and
Windows, it passes app-bound Ctrl+Shift chords (except C, V and U), Ctrl+digit, Ctrl+Tab,
Ctrl+PgUp/PgDn (± Shift), `Ctrl+,`, Double Shift, the leader, and Ctrl+Shift+X for any plain Ctrl+X
action without its own Ctrl+Shift binding. On all platforms, Mod+F, Mod+G and Mod+Shift+G belong to
terminal find (`terminal.find`, `terminal.findNext`, `terminal.findPrev`), Mod+=, Mod+- and Mod+0 (`text.increase`,
`text.decrease` and `text.reset`) adjust that terminal's font size instead of the global UI text
size, and `keymap.json`'s `"terminal": {"shell": [...], "app": [...]}` moves actions either way
(`"*"` in `shell` keeps only the leader).

In a list (missions and tabs, workspaces, branches, Find action, Git operations, shortcuts), Mod+1
through Mod+9 pick the visible rows. Tab in the list of missions takes the query over to the
workspaces.

## Popup screens

Merge requests, Pipelines, Issues, Ports, Docs, Processes and Usage open in a pop-up over the window when a
mission is open (on its repositories, with `All` beside), and as a page when no mission is open. The menu on
the left always opens them as a page; `Open as a page` in the pop-up's head does the same, keeping the same
view, filter and scroll position.

A row that opens another view (a job's log, a merge request, an issue) goes on inside the pop-up with a Back
button. Opening a mission or a file closes it.

| Key | Does |
| --- | --- |
| ↑ ↓, j / k | Move selection |
| 1–9 | Pick and run the nth row |
| Letters | Start the filter |
| Backspace on an empty filter | Return focus to the list |
| Enter | Run the selected row |
| Space | Open Quick Look where available |
| Tab / Shift+Tab | Jump to the next / previous section |
| ←, Mod+[ | Back inside a drilled-in view |
| Esc, opening chord, outside click, × | Close the pop-up and return focus (inner filter text, menu or form takes Esc first) |

A digit picks an answer to an agent's question while the message box is empty; one answer to each question is
sent at once. In the window over other apps it does so once that window has been clicked, and Escape closes the
window. A permission is given by no single key.

Chats have no list among the tools. Mod+K finds a chat by its words, and the menu of its row renames,
archives, deletes or ends it. Past chats are in History, and a new chat of All repositories is in
their row's menu.

## Ports

On the page's list: ↑ ↓ or j / k walk it, Enter opens or forwards the picked port, C copies its URL, E asks for another
local port, X stops forwarding, R looks again, / goes to the filter and Enter there back to the list. The buttons under
the picked port do the same.

## Pickers

Pickers share one fixed key contract. A picker is a list that is filtered from the first letter: branches,
workspaces, shortcuts, the palette. These keys are not rebindable. What else can be done with a row is one
step inside it, on →: a branch has its acts there, a workspace its missions, repositories, Rename and Delete.

| Key | Does |
| --- | --- |
| ↑ ↓, Ctrl+P / Ctrl+N | Move selection |
| Enter | Run the row's primary action |
| Mod+1–9 | Pick the nth row |
| → at the end of the text | Step into the row |
| ←, at the start of the text | Back |
| Backspace on an empty filter | Back |
| Tab / Shift+Tab | First row of the next / previous group |
| Alt+Enter / Shift+F10 / Menu | Open the row's context menu |
| Esc, opening chord, outside click, × | Close the layer and return focus |
