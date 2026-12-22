; Moved from gpui-component 0.9.0, `highlighter/languages/json/highlights.scm` (Apache-2.0, see `LICENSE-gpui-component.txt`).
(comment) @comment

(string) @string
(escape_sequence) @string.escape

(number) @number

(pair key: (string) @property)

[
  (true)
  (false)
] @boolean

(null) @constant.builtin

[
  ","
  ":"
  "{"
  "}"
  "["
  "]"
] @punctuation
