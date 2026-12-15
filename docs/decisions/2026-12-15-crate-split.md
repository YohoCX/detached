# Splitting the client into crates

2026-12-15, decided with the owner.

- The app is split into crates inside this repository, not separate repositories: versions move
  together and `make check` stays one gate.
- First `crates/ui` (`detached-ui`): the theme and shared widgets. It knows no feature; a widget that
  must reach one (open a doc, a key tip) takes a callback or a global the app installs. Then
  `crates/render` (`detached-render`): markdown, mermaid and code highlighting on `ui`'s theme.
- Feature crates come after the popup-screen work lands, once the shell's seams (dock, actions,
  keymap) are cut.
- Views move from gpui-kit components to our own in `ui` step by step; once `ui` covers them, a
  source scan keeps the app off the kit.

Rejected: separate repositories (versioning and CI per repo for no gain while one team ships all of
it); one big move of everything at once.
