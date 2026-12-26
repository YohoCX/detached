# Guided tour

2026-12-16, decided with the owner. Since 0.11.3 the tour tells no news of its own: "What is new" opens
the release notes of the running version, and a step shows the keys of its action.

- **Spotlight tour over the real UI.** Detached teaches how to use it through a step-by-step hints
  overlay drawn directly over the live interface: the window dims with a cutout and accent outline
  around the target control, and a positioned card sits next to it (flipping to stay inside the
  window) with step progress (`n / m`), optional keycaps, `Back`, `Next`/`Done`, and `Skip tour`.
  `Esc` skips, `Enter`/`→` advances, `←` goes back. Steps whose target is missing are skipped
  automatically.
- **Feature-owned guide registration.** Every feature registers its own short guides (`id`, steps
  with target element id, optional action whose keys are shown, and optional screen-preparing action) from
  its own `register(cx)`; `crates/app/src/tour` only collects and presents them. Runtime element
  bounds come from `ui::anchor`, which records clipped screen bounds via `Hitbox` and element state
  in both release and test builds.
- **Welcome once.** `kernel::ui_state` stores `tour.completed`: the first launch on a fresh config
  shows the welcome tour once. `tour.welcome` and `tour.whatsNew` are actions in Find Action and stand
  in Settings › Updates.
- **Interactive launches only.** Auto-start runs only in `main.rs` when neither `--smoke` nor
  headless mode is active, so UI tests, `make smoke`, and `make drive` never trigger a tour on their
  own.

Rejected: a static modal changelog instead of pointing at the live interface; centralizing every
feature's guide inside the tour module; relying on `test_support()` bounds at runtime.
