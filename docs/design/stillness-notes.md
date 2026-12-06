# Detached 0.8.0 · Stillness — D1 Design Notes

Canvas: [stillness.html](stillness.html) (self-contained, offline, 1440×900 per screen, light/dark via `prefers-color-scheme` + toggle; keys `1`–`7` switch screens, `All 7` stacks all screens).

## What changed vs. `vision-stillness.md` (decisions win)

- **No global chat / no "Convert to mission" button:** per `2026-11-27-missions.md`, a new mission starts as a chat in a new, empty session that appears only as its tab until repos are added. The conductor interviews the owner, proposes a way of working in words, and emits a `detached_act` confirmation/launch card (worker, Council, or plan loop) that assembles the worktrees.
- **No mode buttons:** the composer has only model/effort/attach controls and `Send`; the interview determines the execution shape.
- **Accepted IDE fundamentals kept:** sessions as multi-repo worktree sets ("Main checkouts" + named sessions), tabs per session (`Session room`, open code files, diffs, terminals), split panes (`⌘\`), and a first-class reachable file tree (`⌘1`).

---

## Screen-by-screen choices

### 1. Overview
- **3-zone layout:** 220px left rail (`Overview`, `Review`, `Chats`, `Sessions`, enabled `Plugins`, `Manage plugins…`, pinned quota strip), flexible center (`Needs you` → `Ready to accept` → `Working` + floating `⌘K` dispatch), 340px right rail (`Working now`, `Events`, `Processes`).
- **Needs you (F10 + M9):** every waiting item (permission ask with F4 full command/checkout/Always scope, agent question with inline option chips, verified Council fix, stale doc) sits at the top with a 3px amber edge and inline actions — one monochrome pill primary action + ghost secondary actions. Reachable from anywhere via `⌘J`.
- **3-line mission cards:** grouped into `Ready to accept` (green dot + green border hint) and `Working` (neutral pulse dot, amber tag only if blocked on an ask). Strictly 3 lines: title + signal pill, repo/diff/gate summary, commits + F11 run record (model, duration, limit share).
- **Floating `⌘K` dispatch:** elevated glass bar anchored at the bottom center of Overview so jumping to a session, file, `!123`, or typing a new mission stays one chord away without adding another top-bar box.
- **Quota strip:** stays monochrome until a window drops to `≤ 10%` left (e.g. `Week 9% left`), at which point both the number and meter flip to amber (carried from `chat/view.rs:limit`).

### 2. New mission
- **Empty session as tab only:** the left rail's `Sessions` list does not show the new session yet; only the tab bar shows `New mission · M8 Acceptance` with `No repos attached`.
- **Interview → Proposal → `detached_act` card:** shows the conductor asking clarifying questions (merge strategy, push scope, check command), proposing the shape in prose, and presenting the amber-edged confirmation card with: (1) worktrees to create with fixed bases (`F8`), (2) scope estimate (`M10`, scope items/files/repos — never days) plus F11 historical calibration, and (3) one primary pill `Assemble & start loop` alongside ghost `Assemble session only`, `Edit brief`, and `Decline`.
- **Right reference rail:** previews the post-confirmation state (session added to rail, `--add-dir` mounted, disk group created) plus compact Worker and Council launch-card shapes so all three `detached_act` launch cards are reviewed together.

### 3. Session room
- **File tree stays reachable:** switching into a session collapses the 220px left rail into a 44px slim activity rail so the collapsible 212px `Session files` tree (`⌘1`, interactive toggle in the canvas) sits right beside the room without squeezing the diff. Session tabs across the top (`Session room`, `host.rs`, `work.rs`, `Terminal · zsh`) keep code reading and pane splitting first-class.
- **Left column (430px):** combines Turns (with Turn Snapshot diff + inline Restore preview showing kept/reverted files), Group (`080/missions` disk inbox messages + active watches), and Commits ahead of base, plus a compact conductor prompt bar at the bottom.
- **Right column (4 interactive lenses):** `Changes` (multi-repo selector, unified/split diff, `F7`/`⇧F7`, inline amber Diff Notes anchored under lines, and a sticky batch footer `Send 2 notes to conductor →`), `Preview` (Markdown + Rust-rendered Mermaid SVG / images), `Council & CI` (verified findings with Fix/Defer/Dismiss + local gate and CI runs), and `Processes & Files` (defined processes with agent log permissions + touched files list).

### 4. Chat only
- **Centered reading column:** expands the session conversation to a calm 760px prose column (matching existing `theme::chat::PROSE` / `CONVERSATION`), removing side rails while keeping one-click return (`← Session room`), `Continue in terminal` (M13), `Files ⌘1`, and `⌘J`.
- **In-stream cards:** collapsed tool-call group, turn snapshot strip (`Open diff` / `Restore…`), stale-doc amber line, full F4 ask card, and attached chips (`host.rs`, `2 Diff Notes attached`) in the composer.

### 5. Review queue
- **Keyboard-first chrome:** top bar and action row surface exact chords (`A` accept & merge, `C` rework via Diff Notes, `G` Council gate, `S` skip, `J`/`K` queue navigation, `F7`/`⇧F7` hunks).
- **Per-repo acceptance table (M8):** one row per member repo showing fixed base (`F8`), head commit + ahead count, gate result, Council status, and merge result (`Fast-forward clean`), plus `Push & MR set (2 repos)…` outline pill and one primary pill `Accept & merge (2 repos) [A]`.
- **Overlap signal (M12):** queue item #3 (`M14 Codex app-server`) shows an amber `Overlap: backend.rs` pill when another session touches the same file.
- **Inline diff below:** lets the owner scan hunks and hit `C` to drop a Diff Note or `A` to accept without switching views.

### 6. The plan loop
- **Loop summary card + step table (L1):** shows stage branch, trust guard (`Orchestrator · no push · tools: proc, report_step`), overall progress bar, and one row per step (`F1`–`F7`) with fresh/resumed session model, verified commit SHA, gate test count, and F11 duration/limit share, plus M6 compressed gate output for the active step.
- **Right panel (L2–L5):** shows the read-only generated `STATE` stored in `.git/detached/loop` (never committed by Detached), followed by the three pause/guard visual states: **Patience pause** (amber, unchanged failing set/diff hash twice), **Limit sleep** (amber, sleeping to known reset, chats first), and **Trust / dirty-tree checkpoint** (red, backup ref saved, no ref moved).

### 7. States sheet & D2 tokens
- Documents Stillness color rules (Light + Dark hexes), the new D2 `syntax` block, action hierarchy (one monochrome pill primary, ghost secondary, outline, danger), signal badges, spacing scale replacing ~840 `px()` literals, type ramp, radii, and side-by-side Dense (`24px`) vs. Comfortable (`36px`) rows.

---

## Taken from the current UI

- **Primary pill button (`ui::primary_button`):** already monochrome (`primary` bg, `primary_fg` ink, `radius::PILL`) in `crates/app/src/ui/mod.rs` and `themes/slate.json` / `indigo.json`.
- **Ghost buttons, kbd chips, segmented control, chips, status letters:** `ui::quiet_button`, `ui::kbd`, `ui::segmented`, `ui::chip`, `ui::status` (`M/A/D/U/C` outlined mono squares), `ui::dot`, `ui::marker` (2px inset leading bar on selected rows).
- **Window chrome & surfaces:** 38–40px transparent macOS title bar with traffic lights (`shell.rs`), bordered rounded panels on `window_bg` (`ui::panel`), glass overlays (`ui::glass`).
- **Chat & quota idioms:** centered `760px`–`820px` conversation column (`theme::chat`), turn snapshot restore plans (`chat/view.rs:changes`), and `5-hour` / `Week` left meters that turn amber at `≤ 10%` (`chat/view.rs:limit`).
- **Sessions & keymap contracts:** `Main checkouts` + named worktree sessions, per-session tabs, `⌘1` Files, `⌘0` Changes, `⌘K` switcher/dispatch, `⌘N` new session, `F7`/`⇧F7` diff hunks, and WCAG `≥ 4.5:1` contrast invariant (`theme.rs` unit tests).

---

## Open questions for the owner

1. **Left rail behavior in Session room:** collapsing the 220px left rail into a 44px slim rail inside Session room gives room for both the reachable File Tree (212px) and the 2-column room at 1440px. Prefer auto-collapse on entering a session, or keep the full 220px left rail and fold the File Tree by default (`⌘1` to open)?
2. **Overview `⌘K` bar:** should `⌘K` always float at the bottom of Overview as a live dispatch input, or stay a modal overlay (`shell::overlay`) with only a quiet trigger pill in the title bar?
3. **Default theme & existing bundled themes:** does `Stillness` become the new default bundled theme (replacing `Indigo` as `DEFAULT` in `theme.rs`) while keeping `Indigo`/`Slate`/`Fleet`/`Classic`/`Catppuccin` selectable in Settings, or should all bundled themes adopt the Stillness monochrome-selection rule?
4. **Session room left column:** keep `Turns`, `Group`, and `Commits` stacked in one scrollable column (all three visible at once, as drawn), or split them into a segmented sub-switcher (`Turns | Group | Commits`) for very long sessions?
5. **Review queue `A` (Accept & merge):** should `A` merge immediately when every repo is `Fast-forward clean` and gate green, or always require a second `↵` confirmation when merging multiple repos?

---

## Proposed D2 Token List (`crates/app/src/ui/theme.rs`)

### Color & Signal Tokens (Light / Dark)

| Token | Light | Dark | Role |
| --- | --- | --- | --- |
| `ground` (`window_bg`) | `#f2f3f5` | `#0e0f12` | App frame & gaps between panels |
| `panel` (`panel_bg`) | `#ffffff` | `#15161a` | Primary panels, rails, cards |
| `surface_subtle` | `#f7f7f9` | `#1b1d22` | Inset cards, table headers, tab strip |
| `code` | `#fbfbfc` | `#121317` | Code editor, diff, `STATE` blocks |
| `popover` (`popover_bg`) | `#ffffff` | `#1e2026` | Floating `⌘K` dispatch, menus, dialogs |
| `fg` | `#141517` | `#ededf0` | Primary ink (≥ 14:1 contrast) |
| `muted` | `#595d66` | `#9a9da6` | Secondary ink (≥ 5.8:1 contrast) |
| `subtle` | `#666a73` | `#7e828c` | Tertiary metadata, icons (≥ 4.6:1 contrast) |
| `line` | `#e4e5e8` | `#25272e` | Hairline internal dividers |
| `panel_edge` | `#d3d5da` | `#2f323b` | Panel & input borders |
| `hover` | `#1415170c` | `#ffffff0d` | Row & ghost button hover fill |
| `selected` (`active_bg`) | `#14151714` | `#ffffff18` | Monochrome active row fill |
| `selected_ring` | `#141517` | `#d8dae0` | Leading 2px bar & focus ring |
| `primary` / `primary_fg` | `#141517` / `#ffffff` | `#ededf0` / `#0e0f12` | Single monochrome pill primary action |
| `warning` (`signal_wait`) | `#925003` (dot `#d97706`) | `#f0b14b` (dot `#f59e0b`) | Waits for you, stale doc, low quota, pause |
| `success` (`signal_ready`) | `#116329` (dot `#16a34a`) | `#5cd685` (dot `#34d399`) | Ready to accept, gate passed, merged |
| `error` (`signal_fail`) | `#b91c1c` (dot `#dc2626`) | `#f57c7c` (dot `#f87171`) | Failure only (CI, gate, conflict, hard stop) |
| `added` / `deleted` / `modified` | `#116329` / `#b91c1c` / `#5a468c` | `#5cd685` / `#f57c7c` / `#c5b4f5` | Git diff & file status letters |

*Note on `accent` in `theme.rs`:* keep the field for custom/legacy themes, set `accent = primary` in the Stillness theme so chrome stays monochrome at rest.

### New `syntax` Block (D2 — replaces kit defaults; single preview slot so reload leaks nothing)

| Token | Light | Dark |
| --- | --- | --- |
| `syntax.keyword` | `#6b3fa0` | `#c5a3f5` |
| `syntax.string` | `#116329` | `#7ee09b` |
| `syntax.type_name` | `#0f5f7a` | `#74cde0` |
| `syntax.function` | `#1f4e99` | `#8ab8f7` |
| `syntax.number` | `#9a4a06` | `#f0b14b` |
| `syntax.comment` | `#666a73` | `#7e828c` |
| `syntax.constant` | `#8a2c5a` | `#e89bc2` |

### Spacing Scale (`theme::space`, replaces ~840 `px()` literals)

- `space::XXS = px(2.)` — tight inline inset (segmented track padding)
- `space::XS = px(4.)` — chip gap, compact row gap
- `space::SM = px(6.)` — icon-to-label gap, toolbar item gap
- `space::MD = px(8.)` — shell panel gap (`GAP`), standard control gap, card internal padding (dense)
- `space::LG = px(12.)` — panel header padding, card padding, section gap
- `space::XL = px(16.)` — rail section gap, modal padding
- `space::XXL = px(24.)` — Overview section rhythm, centered chat padding
- `space::PAGE = px(32.)` — generous document horizontal margin

### Radii (`theme::radius`)

- `BADGE = 4px`, `LETTER = 5px`, `KBD = 6px`, `SEGMENT = 7px`, `ITEM = 8px`, `WIDGET = 10px`, `PANEL = 12px`, `GLASS = 16px`, `PILL = 999px`

### Type Ramp (`theme::text`)

- `LETTER = 10px` (1.2, 600 mono) — status letters `M/A/D/U/C`
- `LABEL = 11px` (1.35, 600) — uppercase section labels, kbd hints, timestamps
- `SMALL = 12px` (1.45, 400/500) — buttons, mono file paths, diffs, metadata
- `BODY = 13px` (1.45, 400) — default UI text and chat prose
- `TITLE = 14px` (1.4, 600) — card titles, modal subheaders
- `HEADING = 15px` (1.35, 600) — panel & loop headings
- `PAGE = 18px` (1.25, 600) — top-level view headings (`Overview`, Settings pages)

### Density (`theme::density`, persisted via `ui.density`)

| Metric | Dense | Comfortable (default) |
| --- | --- | --- |
| `row_sm` (trees, commits, dense lists) | `24px` | `28px` |
| `row_md` (sessions, queue, nav items) | `28px` | `36px` |
| `card_pad` (needs-you, mission, turn cards) | `10px` | `14px` |
| `list_gap` | `4px` | `8px` |

### D2 `ui/` Widget Additions (one commit each)
- `ui::signal_pill` (amber/green/red/neutral pill with leading dot)
- `ui::needs_card` (3px amber left edge, title/meta/command body, trailing primary pill + ghost actions)
- `ui::mission_card` (strict 3-line summary card for Overview)
- `ui::quota_meter` (monochrome bar turning amber at `≤ 10%`, shared by left rail and composer)
- `ui::diff_note` (inline amber-edged annotation card + sticky batch footer for `DiffView`)
