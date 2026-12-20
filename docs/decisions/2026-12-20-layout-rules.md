# GPUI layout invariants and shared primitives

2026-12-20, settling the layout audit shipped across `crates/ui` and `crates/app`.

- **Truncation and shrinking:** GPUI's `.truncate()` does not set `.min_w_0()`; every dynamic label
  in a flex row pairs `.min_w_0().truncate()` (with `.w_full()` in `items_start` columns). Because
  `ui::pressable` sets `.flex_none()`, shrinkable clickable controls use `ui::pressable_shrink`
  (`crates/ui/src/lib.rs`). Dynamic pills, tags and buttons cap width with `max_w(...)`, inner
  `.min_w_0().truncate()`, and a tooltip.
- **No jitter or height jumps:** ticking numbers use `ui::metric` (`theme::mono(cx)` + reserved
  `min_w`) and label-swapping buttons keep a shared `min_w`; spinner/icon swaps share a fixed
  `ui::icon_slot`; busy actions disable instead of unmounting; hover actions sit in `ui::hover_slot`
  or `ui::hover_slot_tabbable` so row height never changes on hover or focus
  (`crates/ui/src/lib.rs`).
- **Toolbars, scaling and sheets:** never `.flex_wrap()` beside dynamic text or a `flex_1()` spacer
  (split into a shrinking left group and a `flex_none` right group); scale text-coupled dimensions
  and breakpoints through `theme::scale(...)` (`crates/ui/src/theme.rs`); apply
  `flex_none().whitespace_nowrap()` to fixed-height `Button`s and `.overflow_hidden()` to
  fixed-height bars/rows; build `Overlay` sheets with a scrolling `.flex_1().min_h_0().overflow_y_scroll()`
  body and `.flex_none()` footer (`crates/ui/src/overlay.rs`), and put more than two Settings row
  actions on a sub-row.

Why: narrow windows and scaled text sizes exposed clipped labels, wrapped toolbars, jittering
counters and jumping list rows across every vertical.

Rejected: fixing overflow ad hoc in each view instead of shared `crates/ui` primitives; growing row
height on hover or keyboard focus.
