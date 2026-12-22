; Moved from gpui-component 0.9.0, `highlighter/languages/rust/injections.scm` (Apache-2.0, see `LICENSE-gpui-component.txt`).
((macro_invocation
  (token_tree) @injection.content)
 (#set! injection.language "rust")
 (#set! injection.include-children))

((macro_rule
  (token_tree) @injection.content)
 (#set! injection.language "rust")
 (#set! injection.include-children))
