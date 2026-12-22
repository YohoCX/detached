; Moved from gpui-component 0.9.0, `highlighter/languages/html/injections.scm` (Apache-2.0, see `LICENSE-gpui-component.txt`).
((script_element
  (raw_text) @injection.content)
 (#set! injection.language "javascript"))

((style_element
  (raw_text) @injection.content)
 (#set! injection.language "css"))
