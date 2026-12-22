# Architecture: layers, module order, sizes, and a ratchet that only shrinks

Decided 2026-12-20. The owner asked for a structural, modular, clean codebase on classical rules (no
duplicated code, one responsibility, clear layers) and left the design to the lead after two
independent read-only studies (Fable, Gemini Neon High) that agreed on everything below.

## Crates

```
core                    blocking backend, no UI
acp        → core       ACP client, async inside
kernel     → core, acp  live state as GPUI entities, draws nothing
ui         → gpui-kit   theme tokens, widgets, display text (ui::fmt); no workspace crate
render     → ui         markdown, mermaid, code
remote     → server     iroh link; server's binary deps behind its feature
app        → core, kernel, ui, render, remote      binary `detached`
cli        → core       binary `detached-cli`
fakes                   std + serde_json test binaries
forge-fake              dev-only lib
```

- `ui` and `render` leave kernel and core: feature widgets (`repo_picker`, `quota_meter`,
  `agent_resources`, `chat_title`) move to their verticals, theme loading to `app/appearance.rs`,
  persistence and notices reach ui through hooks the app installs. A kernel edit then no longer
  rebuilds ui and render, and "knows no feature" becomes a compile error.
- `detached-cli` gets `crates/cli` on core alone (no GPUI link, no second fat link); the std-only
  `fake_*` binaries get `crates/fakes`.
- Kernel and core stay whole crates: their problem is file size, fixed by the size rules.
- `crates/app` splits into crates later and coarsely: first a module order holds inside the one crate,
  then `crates/frame` (actions, keymap, dock, nav, notices, window, tour), then verticals over 5,000
  lines with no upward reference, `terminal` first. `tests/all.rs` stays one binary.

## Inside `crates/app`

A module names only modules before it, lowest first:

```
util actions pages tour keymap panel dock notices nav window appearance owner        frame
settings repos files                                                     base
plugins processes search jira status_bar usage terminal events docs history
remote council chat waiting forge
sessions session_cli
shell                                                                    composition
```

Verticals talk, in order of preference: a kernel entity or `Resource`; a `Doc` or an action id; a
typed call into a lower vertical's `api.rs`; a registry the lower side owns and the upper side fills
in `register(cx)`. A feature's `mod.rs` holds only `mod` lines, `pub use api::*;` and `register`, so
the compiler keeps others on `api.rs`; `api.rs` has no `impl Render`. A new frame module `window.rs`
owns overlays, the main window and the view mode that features now reach into `shell` for.

Vertical layout: `mod.rs`, `api.rs`, one file per view (a folder of `impl` blocks by region when it
grows), optional `state.rs` (draw-only state, never a kernel copy), `format.rs` (pure data → text),
`settings.rs`, and `<file>/tests.rs` once a file's tests pass 200 lines.

## Provider seam

Every provider name, id, model id, tool wire name and endpoint lives in `core::claude`, `core::codex`
and `crates/acp`. Above them code reads `adapters::Provider` fields and `core::backend` types
(`Tool::is_command`, `Tool::edit_diff`, `Provider::model_label`, `Provider::reach`).

## One home per helper

Display text in `ui::fmt`; notices through `kernel::activity::say`/`notify`; tooltips through
`ui::tooltip`; overlays through `window`; git only in `core::git`. A helper gets a home at its second
user; a one-use helper stays private next to its use.

## Limits and enforcement

- Non-test file ≤ 800 lines, test file ≤ 3,000, function ≤ 120 lines, ≤ 7 arguments, no new
  `#[allow]` (an invariant takes `#[expect(.., reason)]`).
- `crates/core/tests/structure.rs` (std only, runs before clippy in `make check`) checks sizes, the
  module order, vertical shape, the provider seam, banned patterns (long-hand notices, raw tooltips,
  local formatters, literal `px(n)` over 1 outside ui, `std::fs`/`Command::new` above kernel, test
  sleeps, comment blocks, TODO) and identical function bodies. Today's violations sit in baseline files
  under `crates/core/tests/baseline/`; a stale entry fails, so they shrink as code is touched.
- `scripts/ratchet.sh` fails when a baseline's total debt grew against the merge-base with main:
  moving code keeps the debt, splitting lowers it, raising a cap raises it.
- clippy denies `unwrap`/`expect` in app, ui and render outside tests.
- A commit that moves code changes no behavior; a commit that changes behavior moves nothing.

Migration, one branch each, after wave 2: the ratchet with no source change; cli and fakes, ui off
kernel; pure-move splits per directory (chat, remote, shell, repos/search/files, sessions, forge/jira/
plugins/council, kernel, inline tests); `window.rs` and dock registrations; vertical shape; the seam;
helpers; long functions; crates last.

Rejected: one crate per vertical or splitting app before its order holds; splitting kernel or core;
provider crates beside acp; a `types`/`common` crate; an event bus or service traits between
verticals; `clippy::too_many_lines`/`cognitive_complexity` with hundreds of `#[expect]` (the baseline
does more without churn); a clone detector (exact copies are 72 lines, the repeats are idioms named
one by one); renaming every `mod.rs`; cargo-deny in `make check`.

Open for the owner: which token format becomes the one (`1.2k`, `1.2 K`, `1k tk`, `1,234`).
