# Default keymap

**Mod** is Cmd on macOS and Ctrl on Linux and Windows. On Linux, `Super` names the Super key (`Meta` is also accepted in `keymap.json`).

- **Mod+letter does the usual thing:** N new, T terminal, W close, S save, F find, D diff, B branches, J needs-you, E recent files, L line, `,` settings, `.` stop.
- **The pickers:** Mod+P files, Mod+Shift+P commands, Mod+K sessions and tabs, Mod+O places, Ctrl+Tab recent, Shift Shift everything.
- **Mod+1…9 open screens:** 1 files, 2 sessions, 3 changes, 4 preview, 5 council, 6 processes, 7 workers, 8 events, 9 log. The same chord closes the screen.
- **Mod+Shift+Space is the leader.** A letter for every screen and app follows it, and which-key lists them.
- **Arrows:** Alt+↑/↓ switch sessions; panes and tabs move with the platform's own keys.
- **In a terminal on Linux and Windows, add Shift** (as you do for copy and paste).

Record chords in Settings → Keymap. To edit by action id, open `keymap.json` in the config directory
(`~/Library/Application Support/com.w-devs.detached`, `~/.config/com.w-devs.detached` or
`DETACHED_CONFIG_DIR`) and choose Reload in Keymap to apply changes. For example,
`{"file.goto": "Cmd+Shift+N"}` changes Go to File. An empty or invalid override unbinds the action;
an unknown id is ignored. An override to a key without Cmd, Ctrl or Alt (other than function keys)
applies only from navigation. Cmd+Alt+Z is kept free of defaults for rollback, which is not an
action yet. The Owner column names the vertical that owns an action
([verticals](decisions/2026-12-07-vertical-contracts.md)). On macOS the menu keeps Cmd+Q, Cmd+H,
Alt+Cmd+H and Cmd+M; they cannot be overridden.

**Windows:** uses the Linux column without its Ctrl+Alt rows (`panel.rightRail` is unbound on
Windows, where Ctrl+Alt is AltGr). **Layouts:** non-Latin layouts (such as Russian ЙЦУКЕН) match by
physical key; French AZERTY and Czech add Shift to digits (`Mod+Shift+1…9`).

**Changed in this version:** Find Action moved to Mod+Shift+P, Go to File to Mod+P, Places to Mod+O,
Switch Session or Tab to Mod+K, and Git operations to Mod+Shift+G; Linux arrows, tabs and panes
moved off OS-reserved chords. Old chords ⌘⇧A, ⌘⇧O, ⌘⇧H (and Linux Ctrl+Shift+K) stay bound as hidden
second defaults for one release.

Plugin tabs use `plugin.<id>.<tab>`. A tab's commands use `plugin.<id>.<tab>.<action>` while the
tab is active. Bind either form in `keymap.json` and reload. Installed plugins supply no default
chords.

Press Cmd+Shift+Space (Ctrl+Shift+Space on Linux) to see the which-key hint. Follow it with O for
Overview, R for Review, S for Switch Session or Tab, T for Terminal, F for navigation labels, H for
Places, J for Needs you, N for New chat, C for Changes, V for Preview, K for Council Findings, I for CI, X for
Processes & Files, W for Workers, E for Events, B for Branches, M for Merge Requests, G for Pipelines, U for
Council, D for Docs, A for Session Archive, P for Ports, L for Jira, Q for Usage, Space (or the leader again) for Find Action, Z to
maximize the pane, ? for Keyboard Shortcuts, or Right / Down to split. Esc dismisses the hint.
An override can be a sequence of chords separated by spaces, such as `"panel.review": "Ctrl+G R"`.
Each override replaces all default chords for its action. The leader works everywhere, terminals and
text fields included; a custom sequence starting with Cmd (Ctrl on Linux) works in text fields and
in terminals when its first stroke passes the terminal rule, while one starting with a plain key
works only from navigation.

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
| `file.save` | Save the open file | Cmd+S | 0.7.2 | F |
| `file.reveal` | Reveal focused file or chat row in Finder / Show in Folder | Cmd+Shift+R | 0.9.0 | F |
| `nav.back` / `nav.forward` | Back / forward | Cmd+[ / Cmd+] (Alt+Left / Alt+Right on Linux) | M1 | F |
| `panel.project` | Session files | Cmd+1 | M1 | F |
| `panel.chats` | Chats app | — | 0.7.1 | H11 |
| `panel.compare` | Compare Changes | — | 0.7.1 | V2 |
| `panel.projectTab` | Project app | — | 0.7.1 | V2 |
| `panel.events` | Events | Cmd+8, Cmd+Shift+Space E | 0.7.1 | F |
| `panel.repositories` | Repositories app | — | 0.7.1 | V1 |
| `mission.new` | New mission | Cmd+N | 0.8.0 | M1 |
| `session.new` | New Session… | — | Sessions | F |
| `session.adopt` | Adopt Worktrees… | — | Sessions | F |
| `session.addRepo` | Add Repository… | — | Sessions | F |
| `session.archiveCurrent` | Archive Session… | — | Sessions | F |
| `session.rename` | Rename Session… | — | Sessions | F |
| `session.archive` | Session Archive | Cmd+Shift+Space A | Sessions | F |
| `panel.log` | Log for the focused repository | Cmd+9 | M2 | F |
| `panel.council` | Council app | Cmd+Shift+Space U | P1 | P1 |
| `panel.docs` | Docs app | Cmd+Shift+Space D | H7 | H7 |
| `panel.processes` | Processes app | — | H9 | H9 |
| `vcs.update` | Update project (pull) | — | M1 | V1 |
| `vcs.fetch` | Fetch the current repo | — | M1 | V1 |
| `vcs.fetchAll` / `vcs.pullAll` | Fetch / pull all repos | — | M1 | V1 |
| `vcs.checkout` | Checkout Branch… | Cmd+B, Cmd+Shift+Space B | M1 | V1 |
| `vcs.newBranch` / `vcs.deleteBranch` | New / delete branch | — | M1 | V1 |
| `vcs.prune` / `vcs.pruneAll` | Prune remote branches (focused / all session repos) | — | M1 | V1 |
| `vcs.popup` | Git operations popup | Cmd+Shift+G | M1 | V3 |
| `diff.show` | Show diff | Cmd+D | M1 | V2 |
| `diff.next` / `diff.prev` | Next / previous change | F7 / Shift+F7, N / P in a diff | M1 | V2 |
| `app.settings` | Settings (accounts, removed repos, git) | Cmd+, | M1 | V1 |
| `app.quit` | Quit | Ctrl+Q on Linux (Cmd+Q menu on macOS) | 0.9.0 | F |
| `panel.mergeRequests` | Merge Requests app | Cmd+Shift+Space M | M2 | V5 |
| `panel.pipelines` | Pipelines app | Cmd+Shift+Space G | M2 | F |
| `vcs.fileHistory` | History of the open file | — | M2 | V4 |
| `vcs.lineHistory` | History of selected lines in the file editor | — | | V4 |
| `mr.create` | Create a merge request from the current branch | — | M2 | V5 |
| `pipeline.run` | Run a pipeline for a branch | — | M2 | V5 |
| `markdown.preview` | Toggle the preview of an open markdown file | — | M2 | V2 |
| `panel.terminal` | Open a new host terminal in a host workspace. Open or focus the bottom terminal in a local workspace | Cmd+T, Cmd+Shift+Space T | M2 | V7, RM35 |
| `panel.terminalLocal` | Open a new local terminal in the current tab strip | Cmd+Shift+T | 0.8.0 | RM35 |
| `agent.chat` | Open a session chat (in the workspace root or current repo in Main checkouts) | Cmd+Shift+N, Cmd+Shift+Space N | M2 | H11 |
| `agent.chatInRepo` | Choose a repository checkout for a new chat | — | 0.9.3 | H11 |
| `chat.stop` | Stop the running agent in the active chat | Cmd+. | 0.9.0 | H11 |
| `tabs.next` / `tabs.prev` | Next / previous tab in the focused pane | Cmd+Shift+] / Cmd+Shift+[ (Ctrl+PgDn / Ctrl+PgUp on Linux) | W4 | F |
| `panel.sessions` | Show or Hide Sessions | Cmd+2 | Sessions | F |
| `panel.changes` | Changes screen | Cmd+3, Cmd+Shift+Space C | Sessions | F |
| `room.preview` | Preview screen | Cmd+4, Cmd+Shift+Space V | Sessions | F |
| `room.council` | Council Findings screen | Cmd+5, Cmd+Shift+Space K | Sessions | F |
| `room.ci` | CI screen | Cmd+I, Cmd+Shift+Space I | Sessions | F |
| `room.processes` | Processes & Files screen | Cmd+6, Cmd+Shift+Space X | Sessions | F |
| `chat.workers` | Workers board in the session room | Cmd+7, Cmd+Shift+Space W | Sessions | F |
| `text.increase` | Increase Text Size | Cmd+= / Cmd+Shift+= / Cmd++ | 0.8.0 | F1 |
| `text.decrease` | Decrease Text Size | Cmd+- | 0.8.0 | F1 |
| `text.reset` | Reset Text Size | Cmd+0 | 0.8.0 | F1 |
| `panel.overview` | Overview | Cmd+Shift+Space O | 0.8.0 | F |
| `panel.review` | Review | Cmd+Shift+Space R | 0.8.0 | F |
| `review.merge` | Accept and merge in Review | A | 0.8.0 | F |
| `review.confirm` | Confirm an acceptance operation in Review | Enter | 0.8.0 | F |
| `review.next` / `review.prev` | Next / previous session in Review | J / K | 0.8.0 | F |
| `review.rework` | Rework the Review session via Diff Notes | C | 0.8.0 | F |
| `review.skip` | Skip to the next session in Review | S | 0.8.0 | F |
| `panel.rightRail` | Show or Hide Right Rail | Cmd+Alt+B (unbound on Windows) | 0.8.0 | F |
| `session.chatOnly` | Chat Only | Cmd+Shift+M | 0.8.0 | F |
| `peek.toggle` | Quick Look / Peek (contextual Space) | — | 0.8.0 | F |
| `session.switch` | Switch Session or Tab | Cmd+K, Cmd+Shift+Space S | Sessions | F |
| `hints.open` | Show Navigation Labels | F, Cmd+Shift+Space F | 0.8.0 | X4 |
| `keymap.sheet` | Keyboard shortcuts sheet | Cmd+/, ?, Cmd+Shift+Space ? | 0.9.0 | F |
| `waiting.show` | Needs you across sessions and connected hosts | Cmd+J, Cmd+Shift+Space J | 0.8.0 | F |
| `session.next` | Next Session | Alt+Down | Sessions | F |
| `session.prev` | Previous Session | Alt+Up | Sessions | F |
| `pane.splitRight` | Split Right | Cmd+\ (unbound on Linux), Cmd+Shift+Space Right | Sessions | F |
| `pane.splitDown` | Split Down | Cmd+Shift+\ (unbound on Linux), Cmd+Shift+Space Down | Sessions | F |
| `pane.next` | Focus Next Pane | Alt+Tab / F6 on Linux | Sessions | F |
| `pane.prev` | Focus Previous Pane | Alt+Shift+Tab / Shift+F6 on Linux | Sessions | F |
| `pane.maximize` | Maximize or Restore Pane | Cmd+Shift+Enter, Cmd+Shift+Space Z | Sessions | F |
| `pane.close` | Close Pane | Cmd+Shift+W | Sessions | F |
| `tab.close` | Close Tab | Cmd+W | Sessions | F |
| `tabs.switcher` | Switch Tab | Ctrl+Tab | Sessions | F |
| `tabs.switcherBack` | Switch Tab Backward | Ctrl+Shift+Tab | Sessions | F |
| `pane.focusLeft` | Focus Pane Left | Cmd+Alt+Left / Ctrl+Shift+Left on Linux | Sessions | F |
| `pane.resizeLeft` | Resize Pane Left | Ctrl+Cmd+Left / Alt+Shift+Left on Linux | Sessions | F |
| `tab.moveLeft` | Move Tab Left | Cmd+Alt+Shift+Left / Ctrl+Shift+PgUp on Linux | Sessions | F |
| `pane.focusRight` | Focus Pane Right | Cmd+Alt+Right / Ctrl+Shift+Right on Linux | Sessions | F |
| `pane.resizeRight` | Resize Pane Right | Ctrl+Cmd+Right / Alt+Shift+Right on Linux | Sessions | F |
| `tab.moveRight` | Move Tab Right | Cmd+Alt+Shift+Right / Ctrl+Shift+PgDn on Linux | Sessions | F |
| `pane.focusUp` | Focus Pane Up | Cmd+Alt+Up / Ctrl+Shift+Up on Linux | Sessions | F |
| `pane.resizeUp` | Resize Pane Up | Ctrl+Cmd+Up / Alt+Shift+Up on Linux | Sessions | F |
| `tab.moveUp` | Move Tab Up | Cmd+Alt+Shift+Up (unbound on Linux) | Sessions | F |
| `pane.focusDown` | Focus Pane Down | Cmd+Alt+Down / Ctrl+Shift+Down on Linux | Sessions | F |
| `pane.resizeDown` | Resize Pane Down | Ctrl+Cmd+Down / Alt+Shift+Down on Linux | Sessions | F |
| `tab.moveDown` | Move Tab Down | Cmd+Alt+Shift+Down (unbound on Linux) | Sessions | F |
| `workspace.switch` | Places (machine, workspace, session) | Cmd+O, Cmd+Shift+Space H | 0.8.0 | RM31 |
| `remote.connect` | Connect to a host… | — | 0.8.0 | RM31 |
| `ports.open` | Ports screen | Cmd+Shift+Space P | 0.9.0 | RM31 |
| `tour.welcome` | Show welcome tour | — | 0.9.3 | tour |
| `tour.whatsNew` | What's new | — | 0.9.3 | tour |
| `panel.jira` | Issues (Jira and tracker plugins) | Cmd+Shift+Space L | 0.9.3 | Jira |
| `jira.board.up` / `jira.board.down` | Previous / next card on Jira board | Up / Down | 0.9.4 | Jira |
| `jira.board.left` / `jira.board.right` | Previous / next column on Jira board | Left / Right | 0.9.4 | Jira |
| `jira.board.open` | Open selected Jira card detail pane | Enter | 0.9.4 | Jira |
| `jira.board.moveLeft` / `jira.board.moveRight` | Move selected Jira card left / right one column | Shift+Left / Shift+Right | 0.9.4 | Jira |
| `settings.project` | Project Settings… | — | 0.9.4 | Settings |
| `panel.usage` | Usage report | Cmd+Shift+Space Q | 0.9.4 | Usage |
| `extDoc.attach` | Attach external document to chat | — | 0.9.4 | plugins |
| `terminal.selectAll` | Select all in the focused terminal | — | 0.10.0 | V7 |
| `terminal.fontIncrease` | Increase font size in the focused terminal | — | 0.10.0 | V7 |
| `terminal.fontDecrease` | Decrease font size in the focused terminal | — | 0.10.0 | V7 |
| `terminal.fontReset` | Reset font size in the focused terminal | — | 0.10.0 | V7 |

Chords are bound in the window's context, so a focused text field or editor keeps its own binding of
a chord: Cmd+[ and Cmd+] (outdent, indent) in an editable multi-line field, and on macOS Cmd+Shift+F
(replace) in an editor. The viewer's read-only editor is the exception: there the app's chords win,
while Cmd+F (its search) and Cmd+C stay its own. The `review.*` single keys work only in Review, the `jira.board.*` keys work only on the Jira board, and
N / P for `diff.next` / `diff.prev` work only in a diff, outside text fields.

On macOS, a focused terminal passes every app-bound Cmd chord (except Cmd+C and Cmd+V; unbound Cmd+A
selects all), Ctrl+Tab, Alt+Tab/Alt+Shift+Tab, Double Shift and the leader to the app. On Linux and
Windows, it passes app-bound Ctrl+Shift chords (except C, V and U), Ctrl+digit, Ctrl+Tab,
Ctrl+PgUp/PgDn (± Shift), `Ctrl+,`, Double Shift, the leader, and Ctrl+Shift+X for any plain Ctrl+X
action without its own Ctrl+Shift binding. On all platforms, Mod+=, Mod+- and Mod+0 (`text.increase`,
`text.decrease` and `text.reset`) adjust that terminal's font size instead of the global UI text
size, and `keymap.json`'s `"terminal": {"shell": [...], "app": [...]}` moves actions either way
(`"*"` in `shell` keeps only the leader).

In a picker (session switcher, Places, Branches, Find Action, Git operations), Mod+1 through Mod+9
pick the visible rows. Press Tab in the session switcher to hand the query over to Places at the
session level.

## Popup screens

Popup screens (such as Events on Mod+8 and Keyboard Shortcuts on Mod+/) and pickers share one fixed
key contract. These keys are not rebindable. Esc always closes the whole overlay layer; leaving a
screen's filter is Backspace, not Esc. Single-key `review.*` bindings keep working only in Review.

| Key | Screen, list mode | Picker, or a screen while filtering |
| --- | --- | --- |
| ↑ ↓, Ctrl+P / Ctrl+N | Move selection | Move selection |
| j / k | Move selection | Typed |
| 1–9 | Pick the nth visible row (runs Enter) | Mod+1–9 picks in a picker |
| Any other printable key, or / | Starts filtering with that character | Typed |
| Backspace | Back (or close when there is no history) | Deletes; emptying a screen's filter returns to list mode, and Backspace on an empty picker filter goes Back |
| Enter | Run the row's primary action | Same |
| Shift+Enter | Open as a dock tab (screens with a dock app) | Same |
| Mod+Enter | Run the screen's primary footer action | Same |
| Space | Quick Look of the row | Typed |
| → / l | Drill into a child screen or row actions | → when the caret is at the end |
| ← / h, Mod+[ (Alt+← on Linux) | Back, or close when there is no history | ← when the caret is at 0 |
| Tab / Shift+Tab | Next / previous section (or next control when there are no sections, trapped) | Same |
| Shift+F10 / Menu | Open the row's context menu | Same |
| F | Navigation labels | Typed |
| Screen row action letters | Run the row action shown in the footer | Unavailable (dimmed in the footer) |
| Esc, opening chord, outside click, × | Close the layer and return focus | Same |
