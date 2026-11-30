# Detached 0.8.0 · Stillness — Popup Screens Notes

Canvas: [popups.html](popups.html) (self-contained, offline, 1440×900 per use case, light/dark via `prefers-color-scheme` + System/Light/Dark toggle, tonal cards with zero borders and zero colored side stripes — signals are dots only).

---

## Use case choices & plan mapping

| # | Use case | GPUI kind | Plan items | Choice & why |
|---|---|---|---|---|
| **1** | **Mission peek** | `in-window sheet` | D3, M8, M7, F11 | Large `740px` right slide-over sheet over Overview with soft scrim. Lets the owner triage 3-line mission cards (summary, recent turns, per-repo changes, Accept / Rework / Open room) with `Space` + `↑/↓` without losing scroll position on Overview. |
| **2** | **Ask sheet** | `in-window sheet` | F3, F4, F10, M9 | Centered `590px` sheet with scrim showing the untruncated command, workspace, checkout, and exact scope of `Always`. `A` / `W` / `D` answers via F3's stable `AskId` and slides the next waiting item straight in so clearing 4 asks takes 4 keystrokes. |
| **3** | **Quick Look for files** | `in-window peek` | P1, D2, D3 | Centered `790×570` floating peek with **no scrim** so the file tree, commit list, or diff behind it stays legible. Renders syntax-highlighted code (D2 tokens), rendered Markdown + Rust Mermaid SVG, and PNG/image previews (P1) on `Space`, with `←/→` stepping through siblings. |
| **4** | **Event peek** | `popover` | M6, F10, M5 | Lightweight `416px` popover anchored beside the clicked right-rail row (no scrim). Shows M6 compressed CI failures (with inline `Full log` toggle), Council findings (`Fix` / `Defer`), and stale docs (`Update` / `Ignore`) in place; clicking another row replaces the popover cleanly. |
| **5** | **Needs-you HUD** | `PopUp window (above all apps)` | F3, F4, F10, M9 | Compact `392px` non-activating `WindowKind::PopUp` (`NSPanel` on macOS) floating top-right over other apps. Never steals editor focus, lets the owner click Allow / Always / Deny inline, offers `Open Detached →`, and auto-hides at 0 waiting. Wayland fallback: freedesktop D-Bus action notifications + `⌘J`. |
| **6** | **Action toasts** | `in-window peek` | F12, M5, M6, L3 | Bottom-right `382px` stack (worker report, ready to accept, loop paused on limit, CI failed). Each carries exactly one monochrome primary action; non-failures auto-dismiss with hover-to-pause countdown; CI/hard failures stay until dismissed. |
| **7** | **Floating mini monitor** | `Floating` | L1, L3, F11, D3 | Compact `408px` always-on-top `WindowKind::Floating` strip above Detached (for full-screen code reading when rails are hidden) showing live turns, loop step, and quota. Clicking a row expands in place (`560px`) into the Mission peek with `← Strip` returning (one layer at a time). Wayland fallback: pinned in-window corner strip. |
| **8** | **Global dispatch** | `PopUp window (above all apps)` | M1, P2, F2 | Spotlight-style `632px` `WindowKind::PopUp` summoned from any app via `⌘⇧Space` (small native macOS hotkey helper outside GPUI). Searches waiting/recent sessions first, `!123` MRs, files, or turns any typed text into `Start new mission` (M1 empty session tab). Wayland fallback: portal `GlobalShortcuts` / WM shortcut calling `detached --dispatch` via F2's owner socket. |
| **9** | **Rules & platform matrix** | Spec | D2, D3, P4 | Single contract for layering (one layer at a time + `Back`), 4 close paths (`Esc`, outside click, `×`, trigger key), focus return, motion (`120–160 ms`, zero bounce), scrims (sheets only), sizing, keymap, and Wayland fallbacks. |

---

## Open questions for the owner

1. **Needs-you HUD scope (Use case 5):** should the HUD pop automatically whenever any waiting ask arrives while Detached is unfocused (opt-out in Settings), or only for Bash permission asks (excluding agent questions and stale docs so it stays quiet)?
2. **Global dispatch hotkey (Use case 8):** `⌘⇧Space` conflicts with some input-source / Raycast setups — keep `⌘⇧Space` as default (configurable in Settings), or leave the global hotkey unbound until the owner sets one?
3. **Mini monitor expand target (Use case 7):** clicking a row in the Floating strip currently expands the strip itself (`408px → 560px`) into a compact Mission peek. Prefer that self-contained expansion, or should clicking a row raise the main window and open the full `740px` Mission peek sheet?
4. **Action toasts when Detached is unfocused (Use case 6):** keep Action toasts strictly in-window (relying on the Dock badge + Needs-you HUD + OS notification for CI failure when unfocused), or mirror `Ready to accept` and `CI failed` to native OS notifications?
5. **Ship timing for native separate-window popups (5, 7, 8):** ship all in-window overlays (`1–4`, `6`) in **D3** and stage the separate OS windows + macOS hotkey helper (`5`, `7`, `8`) as a follow-up commit after M9/P2, or include `5` (Needs-you HUD) in M9?
