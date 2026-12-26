# Vendored crates

`gpui-pre` is the crate of the same version from crates.io (Apache-2.0) without its examples, tests and benches. It has
two additions and one change:

- `Window::magnify` draws the window's picture enlarged and maps the pointer back.
- `App::window_at_hand` is the window whose work runs now, also in what that window began and left for later: a deferred
  call, an observer, a subscription, a task.
- A press or a scroll keeps away a tip that has not come yet.

To upgrade: put in the new version's files, commit, apply the commits that changed `gpui-pre` after the last plain copy
again, commit, `make check`.
