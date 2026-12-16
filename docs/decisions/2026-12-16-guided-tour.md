# Guided tour and What's new guides

2026-12-16, decided with the owner.

- **Spotlight tour over the real UI.** Detached teaches how to use it through a step-by-step hints
  overlay drawn directly over the live interface: the window dims with a cutout and accent outline
  around the target control, and a positioned card sits next to it (flipping to stay inside the
  window) with step progress (`n / m`), optional keycaps, `Back`, `Next`/`Done`, and `Skip tour`.
  `Esc` skips, `Enter`/`→` advances, `←` goes back. Steps whose target is missing are skipped
  automatically.
- **Feature-owned guide registration.** Every feature registers its own short guides (`id`, `since`
  version, steps with target element id, optional chord, and optional screen-preparing action) from
  its own `register(cx)`; `crates/app/src/tour` only collects and presents them. Runtime element
  bounds come from `ui::anchor`, which records clipped screen bounds via `Hitbox` and element state
  in both release and test builds.
- **Welcome and What's new persistence.** `kernel::ui_state` stores `tour.seenVersion` and
  `tour.completed`. First launch on a fresh config shows the welcome tour once; after an update,
  What's new collects guides whose `since` is newer than the last seen version, then stores the new
  version. Both `"Show welcome tour"` (`tour.welcome`) and `"What's new"` (`tour.whatsNew`) are
  available as actions in Find Action and on the Settings Help page.
- **Interactive launches only.** Auto-start runs only in `main.rs` when neither `--smoke` nor
  headless mode is active, so UI tests, `make smoke`, and `make drive` never trigger a tour on their
  own.

Rejected: a static modal changelog instead of pointing at the live interface; centralizing every
feature's guide inside the tour module; relying on `test_support()` bounds at runtime.
