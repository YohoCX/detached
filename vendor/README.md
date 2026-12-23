# Vendored crates

`gpui-pre` is the crate of the same version from crates.io (Apache-2.0) without its examples, tests and benches. It has
one addition, `Window::magnify`, which draws the window's picture enlarged and maps the pointer back; the commit after the
plain copy is the whole difference.

To upgrade: put in the new version's files, commit, apply that difference again, commit, `make check`.
